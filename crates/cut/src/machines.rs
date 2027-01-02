//! The cutters and plotters a cut job can be set up for: each machine's languages, media size,
//! speed and force ranges and tools.
//!
//! The rows follow the machine table of storytold/stencilcraft (`crates/machine/machines.toml`,
//! Apache-2.0), which gives the source of each value. For the Graphtec machines that table gives the
//! widest media each one loads ([`Machine::media_load_mm`]), and the widest cut
//! ([`Machine::media_width_mm`]) comes from Graphtec's specifications (CE7000 User Manual, Main
//! Specifications, "Max. Cut Area"; CE6000 series datasheet, "Maximum cutting area"). The CE8000,
//! FC8600 and FC9000 rows, and every Graphtec row's [`Conditions`], come from each series' own
//! user manual: the Main Specifications and the speed, force and acceleration settings of a tool
//! condition. The GCC rows take their cutting widths from GCC's product pages ([`crate::gcc`]). The
//! speed and force ranges of the CAMEO 5 line and the Portrait 3 and 4 follow the machine profiles
//! of OpenCutter (<https://github.com/MortyNiners/opencutter>, `src/opencutter/machines/`), and the
//! CAMEO 5 Alpha rows Silhouette America's specifications of each machine. The Roland GX rows take
//! their cutting areas from Roland's GX-24 Reference Guide ("Cutting Area") and the GX-640/500/400/300
//! User's Manual specifications, and the GX-24's widest media from its specification sheet. The
//! Summa rows use normal-mode widths and DM/PL file support from the S Class 2 User's Manual,
//! §§6.2.2–6.2.5. No row has been checked on the machine itself ([`Machine::verified`]).
//!
//! The network ports ([`Machine::network`]) and how to find a machine's address come from the makers'
//! manuals and product pages: the CE7000 User Manual (pp. 209–215, 234, 330, 346 of the PDF), chapter 9
//! of the CE8000 manual, the FC8600 Setup Manual (pp. 8, 11, 14), the FC9000 User's Manual (pp. 198–205,
//! 382, 394), the Jaguar V User Manual V11.0 (pp. 36, 56–63, 102–106), GCC's product pages of the
//! Jaguar VI and the RX II, and the S Class 2 User's Manual (pp. 30–31, 115, 119). Port 9100 comes from
//! Summa's support article on roll cutters and the Ethernet connection, which names no model
//! (<https://summanv.freshdesk.com/support/solutions/articles/43000480880-roll-cutter-add-a-generic-printer-to-windows-10-for-ethernet-connection>).

use std::ops::RangeInclusive;

use craft_plotter::gpgl::silhouette::Generation;

use crate::{Camm, Language};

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
    /// The extension the machine expects for a cut file, when it differs from the language's.
    pub file_extension: Option<&'static str>,
    /// The widest media it cuts across, mm; `None` when not published.
    pub media_width_mm: Option<f64>,
    /// The widest media it loads, mm, where that is wider than it cuts ([`Machine::media_width_mm`]);
    /// `None`: the same.
    pub media_load_mm: Option<f64>,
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
    /// The USB vendor and product ids, where known.
    pub usb: Option<(u16, u16)>,
    /// The tool conditions a GP-GL program sets on the machine; `None`: set on its panel.
    pub conditions: Option<&'static Conditions>,
    /// Whether the row has been checked on the machine itself.
    pub verified: bool,
    /// What to set on the machine, or what is not known.
    pub notes: &'static str,
    /// How its network port takes jobs; `None` when no such port is documented.
    pub network: Option<Network>,
    /// What to do on the machine before a job is sent over its network port, where its manual says it.
    pub network_notes: &'static str,
}

/// How a machine's network port takes jobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    /// Its maker documents a raw connection to port 9100.
    Raw,
    /// It has a network port whose number is not documented.
    Ethernet,
}

impl Network {
    pub const ALL: [Self; 2] = [Self::Raw, Self::Ethernet];

    /// The `network` value of `cut.machines`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Ethernet => "ethernet",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|n| n.id() == s)
    }
}

/// The tool conditions of a Graphtec cutter: numbered sets of tool, speed, force and acceleration
/// that the machine keeps, which a GP-GL program selects with `J` and sets with `!` and `*`.
#[derive(Clone, Debug, PartialEq)]
pub struct Conditions {
    /// The condition numbers run from 1 to this.
    pub count: u8,
    /// The speeds the machine takes, cm/s, from slowest to fastest. A GP-GL program writes a speed
    /// as 100 plus the cm/s.
    pub speeds: &'static [u32],
    /// The forces it takes, in its own steps.
    pub force: RangeInclusive<u32>,
    /// The accelerations it takes, in its own steps.
    pub acceleration: RangeInclusive<u32>,
    /// `(speed, acceleration)`: with an acceleration of `acceleration` and a speed of `speed` cm/s
    /// or faster, the machine works out its own speed and acceleration instead.
    pub worked_out: Option<(u32, u32)>,
}

impl Conditions {
    /// Whether the machine takes a speed of `cm_s`.
    pub fn takes_speed(&self, cm_s: u32) -> bool {
        self.speeds.contains(&cm_s)
    }

    /// The fastest speed it takes, cm/s.
    pub const fn top_speed(&self) -> u32 {
        match self.speeds.last() {
            Some(&s) => s,
            None => 0,
        }
    }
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
const DMPL: &[Language] = &[Language::Dmpl];
const LEGACY: &[Language] = &[Language::Silhouette(Generation::Legacy)];
const CAMEO3: &[Language] = &[Language::Silhouette(Generation::Cameo3)];
const CAMEO4: &[Language] = &[Language::Silhouette(Generation::Cameo4)];

const BLADE_PEN: &[Tool] = &[Tool::Blade, Tool::Pen];
const RATCHET_PEN: &[Tool] = &[Tool::Ratchet, Tool::Pen];
const AUTOBLADE_PEN: &[Tool] = &[Tool::AutoBlade, Tool::Pen];
const PORTRAIT3_TOOLS: &[Tool] = &[Tool::AutoBlade, Tool::Ratchet, Tool::Pen];
const CAMEO3_TOOLS: &[Tool] = &[Tool::AutoBlade, Tool::Ratchet, Tool::DeepCut, Tool::Pen];
const CAMEO4_TOOLS: &[Tool] = &[Tool::AutoBlade, Tool::Ratchet, Tool::DeepCut, Tool::Pen];

const GRAPHTEC_NOTES: &str = "Set the machine's command mode to the language chosen here (GP-GL with 0.1 mm steps). In GP-GL the program can select a tool condition (1 to 8) and set its speed in cm/s, force and acceleration; for the machine to use them, set its cut condition priority to the command rather than the panel. In HP-GL the speed, force and acceleration are set on the machine's panel.";
const CE_LITE_NOTES: &str = "Match the machine's command mode to the language chosen here. For GP-GL use 0.1 mm steps and set Condition Priority to Program to use the job's tool condition, speed, force and acceleration. For HP-GL use Lower Left origin and set speed, force and acceleration on the machine's panel. Maximum cutting length on roll media is 3 m.";
const CE_NOTES: &str = "Set the machine's command mode to the language chosen here (GP-GL with 0.1 mm steps) and use Normal mode, which keeps 8 tool conditions. In GP-GL the program can select a tool condition (1 to 8) and set its speed in cm/s, force and acceleration; for the machine to use them, set its cut condition priority to the command rather than the panel. In HP-GL the speed, force and acceleration are set on the machine's panel.";

/// The speeds of a Graphtec cutter whose top speed is 60 cm/s: 1 to 10 cm/s in steps of 1, then
/// to 60 in steps of 5.
const SPEEDS_60: &[u32] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60];
/// As [`SPEEDS_60`], and 64 cm/s.
const SPEEDS_64: &[u32] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60, 64];
/// 1 to 10 cm/s in steps of 1, then to 70 in steps of 5, and 71.
const SPEEDS_71: &[u32] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60, 65, 70, 71];
/// 1 to 10 cm/s in steps of 1, then to 105 in steps of 5.
const SPEEDS_105: &[u32] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95, 100, 105];

/// The tool conditions of a CE series cutter that takes `speeds` and forces up to `force`, with
/// accelerations up to `acceleration`.
const fn ce(speeds: &'static [u32], force: u32, acceleration: u32, worked_out: Option<(u32, u32)>) -> Conditions {
    Conditions { count: 8, speeds, force: 1..=force, acceleration: 1..=acceleration, worked_out }
}

// Graphtec CE LITE-50 User's Manual (Rev. 2), sections 5.1–5.3 and Appendix A.1.
const CE_LITE_50: Conditions = ce(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 15, 20, 25, 30, 35, 40, 45, 50], 26, 2, None);

/// The CE6000-40 and CE7000-40 differ in force.
const CE6000_40: Conditions = ce(SPEEDS_60, 31, 3, None);
const CE7000_40: Conditions = ce(SPEEDS_60, 38, 3, None);
/// The 60 cm wide CE models, and the CE8000-40, which takes 64 cm/s too: at 64 cm/s with
/// acceleration 3 they work out their own speed and acceleration.
const CE_64: Conditions = ce(SPEEDS_64, 38, 3, Some((64, 3)));
/// The wide CE models: with acceleration 2 they work out their own speed and acceleration at
/// 65 cm/s and above.
const CE_71: Conditions = ce(SPEEDS_71, 38, 2, Some((65, 2)));
/// The FC8600 and FC9000 series.
const FC: Conditions = Conditions { count: 8, speeds: SPEEDS_105, force: 1..=48, acceleration: 1..=8, worked_out: None };

/// A Graphtec cutting plotter with tool conditions `conditions`, which cuts at most `width` mm
/// across and loads media up to `loads` mm wide.
const fn graphtec(id: &'static str, name: &'static str, width: f64, loads: f64, conditions: &'static Conditions, notes: &'static str) -> Machine {
    Machine {
        id,
        name,
        languages: HPGL_GPGL,
        file_extension: None,
        media_width_mm: Some(width),
        media_load_mm: Some(loads),
        media_length_mm: None,
        speed: Some(1..=conditions.top_speed()),
        force: Some(*conditions.force.start()..=*conditions.force.end()),
        holders: 1,
        tools: BLADE_PEN,
        usb: None,
        conditions: Some(conditions),
        verified: false,
        notes,
        network: None,
        network_notes: "",
    }
}

/// A CE series cutter.
const fn graphtec_ce(id: &'static str, name: &'static str, width: f64, loads: f64, conditions: &'static Conditions) -> Machine {
    graphtec(id, name, width, loads, conditions, CE_NOTES)
}

const CE7000_NETWORK: &str = "The cutter's network port works in Normal mode only. Its address is on the panel: press PAUSE/MENU, then I/F, and choose LAN on the second screen. DHCP is off at first and the address is 192.168.0.1, which many routers use too, so give the cutter an address of its own. Set COMMAND to the job's language instead of AUTO, and send while the cutter shows READY.";
const CE8000_NETWORK: &str = "DHCP is off at first. The wired and the wireless connection need different addresses. Whether the cutter has a wired network port depends on where it was sold.";
const FC9000_NETWORK: &str = "The cutter's address is on the panel: press PAUSE/MENU, then I/F, and choose LAN on the second screen. DHCP is off at first and the address is 192.168.0.1, which many routers use too, so give the cutter an address of its own.";

/// A CE7000 series cutter.
const fn graphtec_ce7000(id: &'static str, name: &'static str, width: f64, loads: f64, conditions: &'static Conditions) -> Machine {
    Machine { network: Some(Network::Ethernet), network_notes: CE7000_NETWORK, ..graphtec_ce(id, name, width, loads, conditions) }
}

/// A CE8000 series cutter.
const fn graphtec_ce8000(id: &'static str, name: &'static str, width: f64, loads: f64, conditions: &'static Conditions) -> Machine {
    Machine { network: Some(Network::Ethernet), network_notes: CE8000_NETWORK, ..graphtec(id, name, width, loads, conditions, GRAPHTEC_NOTES) }
}

/// An FC8600 series cutter.
const fn graphtec_fc8600(id: &'static str, name: &'static str, width: f64, loads: f64) -> Machine {
    Machine { network: Some(Network::Ethernet), ..graphtec(id, name, width, loads, &FC, GRAPHTEC_NOTES) }
}

/// An FC9000 series cutter.
const fn graphtec_fc9000(id: &'static str, name: &'static str, width: f64, loads: f64) -> Machine {
    Machine { network_notes: FC9000_NETWORK, ..graphtec_fc8600(id, name, width, loads) }
}

const GCC_NOTES: &str = "HP-GL at 40 steps to the millimeter. Force, speed and blade offset are set on the machine's panel. Which USB product id the model reports is not known.";

/// A GCC cutting plotter whose cutting width is `width` mm.
const fn gcc(id: &'static str, name: &'static str, width: f64) -> Machine {
    Machine {
        id,
        name,
        languages: HPGL,
        file_extension: None,
        media_width_mm: Some(width),
        media_load_mm: None,
        media_length_mm: None,
        speed: None,
        force: None,
        holders: 1,
        tools: BLADE_PEN,
        usb: None,
        conditions: None,
        verified: false,
        notes: GCC_NOTES,
        network: None,
        network_notes: "",
    }
}

const JAGUAR_V_NETWORK: &str = "To see the cutter's address, press ON/OFF LINE so that the cutter is off line, then MISC, and go to IP Address with the arrow keys. DHCP is off at first. Put the cutter back on line before you send.";

/// A GCC cutting plotter with a network port.
const fn gcc_network(id: &'static str, name: &'static str, width: f64) -> Machine {
    Machine { network: Some(Network::Ethernet), ..gcc(id, name, width) }
}

/// A GCC Jaguar V.
const fn gcc_jaguar_v(id: &'static str, name: &'static str, width: f64) -> Machine {
    Machine { network_notes: JAGUAR_V_NETWORK, ..gcc_network(id, name, width) }
}

/// A Summa S Class 2 preset. The cutter reads its cut files from a USB flash drive or over the network.
const fn summa_s2(id: &'static str, name: &'static str, width: f64, loads: f64) -> Machine {
    Machine {
        id,
        name,
        languages: DMPL,
        file_extension: Some("dmp"),
        media_width_mm: Some(width),
        media_load_mm: Some(loads),
        media_length_mm: None,
        speed: None,
        force: None,
        holders: 1,
        tools: BLADE_PEN,
        usb: None,
        conditions: None,
        verified: false,
        notes: "Send the job over the network, or export a DMPL (.dmp) file for the cutter's USB flash drive. Set the tool, force and speed on the cutter. The cutting width is for Normal mode.",
        network: Some(Network::Raw),
        network_notes: "To see the cutter's address, press the status bar on its screen, then LAN, then Status. DHCP is on at first, so the address can change: set a fixed one.",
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
        file_extension: None,
        media_width_mm: Some(width),
        media_load_mm: None,
        media_length_mm: Some(length),
        speed: Some(1..=max_speed),
        force: Some(1..=max_force),
        holders,
        tools,
        usb: Some((0x0b4d, product)),
        conditions: None,
        verified: false,
        notes: "",
        network: None,
        network_notes: "",
    }
}

const GX24: &[Language] = &[Language::Camm(Camm::Gx24)];
const GX_PRO: &[Language] = &[Language::Camm(Camm::GxPro)];
const BLADE: &[Tool] = &[Tool::Blade];

/// The USB vendor id of Roland DG.
pub const ROLAND_USB_VENDOR: u16 = 0x0b75;

const ROLAND_GX24_NOTES: &str = "Speed, force and blade offset are set on the machine's panel. Without registration marks, set the origin on the machine: the cut's lowest point lands level with it. Print and cut takes three 10 mm circles (registration marks roland-3); their positions and the point the cut is measured from have not been checked on the machine.";
const ROLAND_GX_PRO_NOTES: &str = "Speed, force and blade offset are set on the machine's panel. Without registration marks, set the origin on the machine: the cut's lowest point lands level with it. Print and cut takes four 10 mm circles (registration marks roland-4) with the machine's CROPMARK menu at SENSOR MODE; their positions and the point the cut is measured from have not been checked on the machine.";

/// A Roland GX cutter that cuts at most `width` mm across and loads media up to `loads` mm wide,
/// with USB product id `product`.
const fn roland_gx(id: &'static str, name: &'static str, languages: &'static [Language], width: f64, loads: f64, product: u16) -> Machine {
    let notes = if matches!(languages, [Language::Camm(Camm::Gx24)]) { ROLAND_GX24_NOTES } else { ROLAND_GX_PRO_NOTES };
    Machine {
        id,
        name,
        languages,
        file_extension: None,
        media_width_mm: Some(width),
        media_load_mm: Some(loads),
        media_length_mm: Some(24_998.0),
        speed: None,
        force: None,
        holders: 1,
        tools: BLADE,
        usb: Some((ROLAND_USB_VENDOR, product)),
        conditions: None,
        verified: false,
        notes,
        network: None,
        network_notes: "",
    }
}

/// The USB vendor id of the CAMEO 5 Alpha line, which differs from the other Silhouette machines'.
const ALPHA_VENDOR: u16 = 0x3844;

const ALPHA_NOTES: &str = "Speed 1 to 30 is cm per second: the cutting speeds up to 300 mm/s in the published specifications. The faster sketch-pen speed is not set by the program.";

/// Every machine, generic ones first.
pub static MACHINES: [Machine; 70] = [
    Machine {
        id: "generic-hpgl",
        name: "Generic HP-GL cutter",
        languages: HPGL,
        file_extension: None,
        media_width_mm: None,
        media_load_mm: None,
        media_length_mm: None,
        speed: None,
        force: None,
        holders: 1,
        tools: BLADE_PEN,
        usb: None,
        conditions: None,
        verified: false,
        notes: "Most sign cutters read HP-GL. Force and speed are set on the machine's panel. Give the loaded media's size.",
        network: None,
        network_notes: "",
    },
    Machine {
        id: "generic-gpgl",
        name: "Generic GP-GL cutter",
        languages: GPGL,
        file_extension: None,
        media_width_mm: None,
        media_load_mm: None,
        media_length_mm: None,
        speed: Some(1..=10),
        force: None,
        holders: 1,
        tools: BLADE_PEN,
        usb: None,
        conditions: None,
        verified: false,
        notes: "Any GP-GL cutter at 0.1 mm steps. Speed 1 to 10 is a share of the machine's top speed; force is set on its panel. Give the loaded media's size.",
        network: None,
        network_notes: "",
    },
    Machine {
        id: "generic-dmpl",
        name: "Generic DMPL cutter",
        languages: DMPL,
        file_extension: None,
        media_width_mm: None,
        media_load_mm: None,
        media_length_mm: None,
        speed: None,
        force: None,
        holders: 1,
        tools: BLADE_PEN,
        usb: None,
        conditions: None,
        verified: false,
        notes: "Any DMPL cutter or plotter at 0.001 in steps. The program has not been checked on a machine: test it on scrap first. Force and speed are set on the machine's panel. Give the loaded media's size.",
        network: None,
        network_notes: "",
    },
    // Appendix A.1 distinguishes the 498 mm cut width from the 478 mm precision-guaranteed width.
    // The roll's 3 m maximum cut does not set the loaded media length used for the HP-GL origin.
    graphtec("graphtec-ce-lite-50", "Graphtec CE LITE-50", 498.0, 508.0, &CE_LITE_50, CE_LITE_NOTES),
    graphtec_ce("graphtec-ce6000-40", "Graphtec CE6000-40", 375.0, 484.0, &CE6000_40),
    graphtec_ce("graphtec-ce6000-60", "Graphtec CE6000-60", 603.0, 712.0, &CE_64),
    graphtec_ce("graphtec-ce6000-120", "Graphtec CE6000-120", 1213.0, 1346.0, &CE_71),
    graphtec_ce7000("graphtec-ce7000-40", "Graphtec CE7000-40", 375.0, 484.0, &CE7000_40),
    graphtec_ce7000("graphtec-ce7000-60", "Graphtec CE7000-60", 603.0, 712.0, &CE_64),
    graphtec_ce7000("graphtec-ce7000-130", "Graphtec CE7000-130", 1270.0, 1372.0, &CE_71),
    graphtec_ce7000("graphtec-ce7000-160", "Graphtec CE7000-160", 1524.0, 1626.0, &CE_71),
    graphtec_ce8000("graphtec-ce8000-40", "Graphtec CE8000-40", 375.0, 484.0, &CE_64),
    graphtec_ce8000("graphtec-ce8000-60", "Graphtec CE8000-60", 603.0, 712.0, &CE_64),
    graphtec_ce8000("graphtec-ce8000-130", "Graphtec CE8000-130", 1270.0, 1372.0, &CE_71),
    graphtec_fc8600("graphtec-fc8600-60", "Graphtec FC8600-60", 610.0, 770.0),
    graphtec_fc8600("graphtec-fc8600-75", "Graphtec FC8600-75", 762.0, 920.0),
    graphtec_fc8600("graphtec-fc8600-100", "Graphtec FC8600-100", 1067.0, 1224.0),
    graphtec_fc8600("graphtec-fc8600-130", "Graphtec FC8600-130", 1372.0, 1529.0),
    graphtec_fc8600("graphtec-fc8600-160", "Graphtec FC8600-160", 1626.0, 1850.0),
    graphtec_fc9000("graphtec-fc9000-75", "Graphtec FC9000-75", 762.0, 920.0),
    graphtec_fc9000("graphtec-fc9000-100", "Graphtec FC9000-100", 1067.0, 1224.0),
    graphtec_fc9000("graphtec-fc9000-140", "Graphtec FC9000-140", 1372.0, 1529.0),
    graphtec_fc9000("graphtec-fc9000-160", "Graphtec FC9000-160", 1626.0, 1850.0),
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
        file_extension: None,
        media_width_mm: None,
        media_load_mm: None,
        media_length_mm: None,
        speed: None,
        force: None,
        holders: 2,
        tools: AUTOBLADE_PEN,
        usb: Some((0x0b4d, 0x113d)),
        conditions: None,
        verified: false,
        notes: "Listed by its USB ids only. No program is written for the Curio 2 yet: how it takes its bed's work area, tool height and media thickness is not known.",
        network: None,
        network_notes: "",
    },
    gcc("gcc-expert-ii-24", "GCC Expert II 24", 600.0),
    gcc("gcc-expert-ii-24-lx", "GCC Expert II 24 LX", 600.0),
    gcc("gcc-expert-ii-52", "GCC Expert II 52", 1320.0),
    gcc("gcc-expert-ii-52-lx", "GCC Expert II 52 LX", 1320.0),
    gcc_jaguar_v("gcc-jaguar-v-61", "GCC Jaguar V 61", 610.0),
    gcc_jaguar_v("gcc-jaguar-v-61-lx", "GCC Jaguar V 61 LX", 610.0),
    gcc_jaguar_v("gcc-jaguar-v-101", "GCC Jaguar V 101", 1016.0),
    gcc_jaguar_v("gcc-jaguar-v-101-lx", "GCC Jaguar V 101 LX", 1016.0),
    gcc_jaguar_v("gcc-jaguar-v-132", "GCC Jaguar V 132", 1320.0),
    gcc_jaguar_v("gcc-jaguar-v-132-lx", "GCC Jaguar V 132 LX", 1320.0),
    gcc_jaguar_v("gcc-jaguar-v-163", "GCC Jaguar V 163", 1627.0),
    gcc_jaguar_v("gcc-jaguar-v-163-lx", "GCC Jaguar V 163 LX", 1627.0),
    gcc_jaguar_v("gcc-jaguar-v-183-lx", "GCC Jaguar V 183 LX", 1830.0),
    gcc_network("gcc-jaguar-vi-61", "GCC Jaguar VI 61", 618.0),
    gcc_network("gcc-jaguar-vi-101", "GCC Jaguar VI 101", 1018.0),
    gcc_network("gcc-jaguar-vi-137", "GCC Jaguar VI 137", 1380.0),
    gcc_network("gcc-jaguar-vi-163", "GCC Jaguar VI 163", 1633.0),
    gcc_network("gcc-jaguar-vi-183", "GCC Jaguar VI 183", 1838.0),
    gcc_network("gcc-rx-ii-61", "GCC RX II 61", 610.0),
    // The product page's table gives 1010 mm and GCC's catalog 1016 mm: the narrower is kept.
    gcc_network("gcc-rx-ii-101s", "GCC RX II 101S", 1010.0),
    gcc_network("gcc-rx-ii-132s", "GCC RX II 132S", 1320.0),
    gcc_network("gcc-rx-ii-183s", "GCC RX II 183S", 1830.0),
    roland_gx("roland-gx-24", "Roland GX-24", GX24, 584.0, 700.0, 0x017d),
    roland_gx("roland-gx-300", "Roland GX-300", GX_PRO, 737.0, 915.0, 0x015e),
    roland_gx("roland-gx-400", "Roland GX-400", GX_PRO, 1000.0, 1178.0, 0x015f),
    roland_gx("roland-gx-500", "Roland GX-500", GX_PRO, 1195.0, 1372.0, 0x0160),
    roland_gx("roland-gx-640", "Roland GX-640", GX_PRO, 1575.0, 1842.0, 0x0163),
    summa_s2("summa-s2-75", "Summa S Class 2 75", 742.0, 840.0),
    summa_s2("summa-s2-120", "Summa S Class 2 120", 1200.0, 1300.0),
    summa_s2("summa-s2-140", "Summa S Class 2 140", 1350.0, 1450.0),
    summa_s2("summa-s2-160", "Summa S Class 2 160", 1580.0, 1680.0),
];
