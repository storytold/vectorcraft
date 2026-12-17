//! GCC cutters' own commands beside HP-GL: the panel settings a program can set, the queries that
//! read the settings, the model name, the loaded media and the scale factors back, and the
//! replies to them.
//!
//! GCC cutters (Expert II, Jaguar V, Jaguar VI and RX II) read HP-GL at 40 steps to the millimeter
//! ([Expert II](https://www.gccworld.com/product/cutting-plotter-standard/expert-ii),
//! [Jaguar V](https://www.gccworld.com/product/cutting-plotter-supremacy/jaguar-v),
//! [Jaguar VI](https://www.gccworld.com/product/cutting-plotter-supremacy/jaguar6),
//! [RX II](https://www.gccworld.com/product/cutting-plotter-supremacy/rx-ii)), and take commands of
//! their own that start with ESC and end with `:`. The panel settings and the queries here, their
//! order and how a reply is split into fields are VectorCraft's own rules; none of them has been
//! tried on a cutter.
//!
//! Nothing here talks to a device: commands come out as bytes and replies go in as bytes.

use std::ops::RangeInclusive;

use crate::{Error, Machine};

/// The USB vendor id of GCC's cutters.
pub const USB_VENDOR: u16 = 0x0F0B;
/// The USB product ids VectorCraft takes as a GCC cutter's. Which id is which model is not known.
pub const USB_PRODUCTS: [RangeInclusive<u16>; 2] = [0x8002..=0x805F, 0x8100..=0x815F];
/// HP-GL steps to the millimeter.
pub const STEPS_PER_MM: f64 = 40.0;
/// The most bytes of a reply that are read; the rest is ignored.
pub const MAX_REPLY_LEN: usize = 64;
/// The largest sensor offset [`sensor_offset`] writes, mm on each axis: VectorCraft's own bound.
pub const MAX_SENSOR_OFFSET_MM: f64 = 100.0;

const ESC: u8 = 0x1B;

/// Whether a USB device with these ids is a GCC cutter.
pub fn is_usb_cutter(vendor: u16, product: u16) -> bool {
    vendor == USB_VENDOR && USB_PRODUCTS.iter().any(|r| r.contains(&product))
}

/// A series of GCC cutters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Series {
    ExpertII,
    JaguarV,
    JaguarVI,
    RxII,
}

impl Series {
    /// The blade forces a panel setting takes, grams, as the series' product page gives them.
    pub fn force_g(self) -> RangeInclusive<u32> {
        match self {
            Self::ExpertII => 10..=350,
            Self::JaguarV | Self::RxII => 5..=600,
            Self::JaguarVI => 5..=700,
        }
    }

    /// The series of a model name as the cutter reports it ([`Query::Model`]), for example
    /// `Expert II 52 LX` or `RX II 61`.
    pub fn from_model_name(name: &str) -> Option<Self> {
        let words: Vec<String> = name.split_whitespace().map(str::to_ascii_uppercase).collect();
        let word = |i: usize| words.get(i).map(String::as_str);
        match (word(0), word(1)) {
            (Some("EXPERT"), Some("II")) => Some(Self::ExpertII),
            (Some("JAGUAR"), Some("V")) => Some(Self::JaguarV),
            (Some("JAGUAR"), Some("VI")) => Some(Self::JaguarVI),
            (Some("RX"), Some("II")) => Some(Self::RxII),
            _ => None,
        }
    }

    /// The series of a machine from `cut.machines`, or `None` for a machine that is not a GCC one.
    pub fn of(machine: &Machine) -> Option<Self> {
        Self::of_id(machine.id)
    }

    /// The series of a `cut.machines` id, or `None` for a machine that is not a GCC one.
    pub fn of_id(id: &str) -> Option<Self> {
        if id.starts_with("gcc-expert-ii-") {
            Some(Self::ExpertII)
        } else if id.starts_with("gcc-jaguar-vi-") {
            Some(Self::JaguarVI)
        } else if id.starts_with("gcc-jaguar-v-") {
            Some(Self::JaguarV)
        } else if id.starts_with("gcc-rx-ii-") {
            Some(Self::RxII)
        } else {
            None
        }
    }
}

/// A blade offset the panel offers, in the order of its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BladeOffset {
    Mm0,
    Mm0_175,
    Mm0_25,
    Mm0_275,
    Mm0_3,
    Mm0_5,
    Mm0_75,
    Mm1,
}

impl BladeOffset {
    pub const ALL: [Self; 8] = [Self::Mm0, Self::Mm0_175, Self::Mm0_25, Self::Mm0_275, Self::Mm0_3, Self::Mm0_5, Self::Mm0_75, Self::Mm1];

    /// The offset, micrometers.
    pub fn um(self) -> u32 {
        match self {
            Self::Mm0 => 0,
            Self::Mm0_175 => 175,
            Self::Mm0_25 => 250,
            Self::Mm0_275 => 275,
            Self::Mm0_3 => 300,
            Self::Mm0_5 => 500,
            Self::Mm0_75 => 750,
            Self::Mm1 => 1000,
        }
    }

    /// Its place in the panel's list, from 0: what a panel setting sends.
    pub fn index(self) -> u8 {
        match self {
            Self::Mm0 => 0,
            Self::Mm0_175 => 1,
            Self::Mm0_25 => 2,
            Self::Mm0_275 => 3,
            Self::Mm0_3 => 4,
            Self::Mm0_5 => 5,
            Self::Mm0_75 => 6,
            Self::Mm1 => 7,
        }
    }

    /// The offset of `um` micrometers, exactly.
    pub fn from_um(um: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.um() == um)
    }
}

/// Settings to write to the cutter's panel. A `None` leaves that setting as the panel has it. The
/// list settings take a place in the panel's list, from 0; the lists' lengths are the cutter's,
/// and a place past the end is the cutter's to refuse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanelSettings {
    pub blade_offset: Option<BladeOffset>,
    pub media_weight: Option<u8>,
    pub vector_quality: Option<u8>,
    pub smoothing: Option<u8>,
    pub auto_unroll: Option<u8>,
    pub media_type: Option<u8>,
    /// Blade force, grams.
    pub force_g: Option<u32>,
    /// The blade holder's place in the panel's list.
    pub holder: Option<u8>,
}

/// One `ESC.C1;<id>;<value>:` setting.
fn set(out: &mut Vec<u8>, id: u8, value: u32) {
    out.push(ESC);
    out.extend_from_slice(format!(".C1;{id};{value}:").as_bytes());
}

/// The command that writes `settings` to a cutter of `series`: each setting given, in the order of
/// its id, then `ESC.C1;0:`, which makes the cutter take them, then the blade holder when it is
/// given. Refused when nothing is given or the force is outside the series' range.
pub fn panel_settings(series: Series, settings: &PanelSettings) -> Result<Vec<u8>, Error> {
    if *settings == PanelSettings::default() {
        return Err(Error::Invalid("no panel setting to write".into()));
    }
    let forces = series.force_g();
    if let Some(f) = settings.force_g.filter(|f| !forces.contains(f)) {
        return Err(Error::Invalid(format!("force {f} g is outside {} to {} g", forces.start(), forces.end())));
    }
    let lists = [
        (16, settings.blade_offset.map(BladeOffset::index)),
        (17, settings.media_weight),
        (18, settings.vector_quality),
        (19, settings.smoothing),
        (20, settings.auto_unroll),
        (21, settings.media_type),
    ];
    let mut out = Vec::new();
    for (id, value) in lists {
        if let Some(v) = value {
            set(&mut out, id, u32::from(v));
        }
    }
    if let Some(f) = settings.force_g {
        set(&mut out, 22, f);
    }
    out.push(ESC);
    out.extend_from_slice(b".C1;0:");
    if let Some(h) = settings.holder {
        set(&mut out, 32, u32::from(h));
    }
    Ok(out)
}

/// The command that sets the optical sensor's offset from the blade: the `current` offset plus the
/// `adjust`ment on each axis, mm, plus half a micrometer, in steps truncated toward zero, then
/// `ESC.C1;0:`. Refused when a value is not finite or the offset is past
/// [`MAX_SENSOR_OFFSET_MM`].
pub fn sensor_offset(current_mm: (f64, f64), adjust_mm: (f64, f64)) -> Result<Vec<u8>, Error> {
    let steps = |c: f64, a: f64, axis: &str| {
        let mm = c + a;
        if !mm.is_finite() || mm.abs() > MAX_SENSOR_OFFSET_MM {
            return Err(Error::Invalid(format!("sensor offset {axis} {mm} mm is outside ±{MAX_SENSOR_OFFSET_MM} mm")));
        }
        // In range by the check above: at most 4,000 steps either way.
        Ok(((mm + 0.0005) * STEPS_PER_MM).trunc() as i64)
    };
    let x = steps(current_mm.0, adjust_mm.0, "x")?;
    let y = steps(current_mm.1, adjust_mm.1, "y")?;
    let mut out = vec![ESC];
    out.extend_from_slice(format!(".D6;{x};{y}:").as_bytes());
    out.push(ESC);
    out.extend_from_slice(b".C1;0:");
    Ok(out)
}

/// A question to the cutter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Query {
    /// The panel settings: [`parse_conditions`].
    Conditions,
    /// The scale factors: [`parse_scale`].
    Scale,
    /// The model name: [`parse_model`].
    Model,
    /// The blade holder: [`parse_holder`].
    Holder,
    /// The loaded media's size: [`parse_media`].
    Media,
}

impl Query {
    /// The query's bytes, CR LF at the end.
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Conditions => b"\x1b.R1:\r\n",
            Self::Scale => b"\x1b.R3:\r\n",
            Self::Model => b"\x1b.R4:\r\n",
            Self::Holder => b"\x1b.R6:\r\n",
            Self::Media => b"OH;\r\n",
        }
    }
}

/// A reply's fields: its first [`MAX_REPLY_LEN`] bytes as text, split at commas and CRs, with
/// semicolons dropped. Bytes that are not ASCII are refused.
pub fn fields(reply: &[u8]) -> Result<Vec<String>, Error> {
    let reply = &reply[..reply.len().min(MAX_REPLY_LEN)];
    if !reply.is_ascii() {
        return Err(Error::Invalid("the reply holds bytes that are not ASCII".into()));
    }
    let text: String = reply.iter().filter(|&&b| b != b';').map(|&b| if b == b'\r' { ',' } else { char::from(b) }).collect();
    Ok(text.split(',').map(str::to_string).collect())
}

/// The reply's fields, refused when it has fewer than `need`.
fn at_least(reply: &[u8], need: usize, what: &str) -> Result<Vec<String>, Error> {
    let f = fields(reply)?;
    if f.len() < need {
        return Err(Error::Invalid(format!("the {what} reply has {} fields, not at least {need}", f.len())));
    }
    Ok(f)
}

fn number<T: std::str::FromStr>(fields: &[String], i: usize, what: &str) -> Result<T, Error> {
    let text = fields.get(i).map_or("", |s| s.trim());
    text.parse().map_err(|_| Error::Invalid(format!("field {i} of the {what} reply is not a number: {text:?}")))
}

fn finite(fields: &[String], i: usize, what: &str) -> Result<f64, Error> {
    let v: f64 = number(fields, i, what)?;
    if v.is_finite() { Ok(v) } else { Err(Error::Invalid(format!("field {i} of the {what} reply is not finite"))) }
}

/// The panel settings a [`Query::Conditions`] reply reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conditions {
    /// Blade force, grams.
    pub force_g: u32,
    /// Blade offset, micrometers.
    pub blade_offset_um: u32,
    /// The blade offset, when it is one the panel's list holds.
    pub blade_offset: Option<BladeOffset>,
    /// The vector quality's place in the panel's list.
    pub vector_quality: u32,
    /// The smoothing's place in the panel's list.
    pub smoothing: u32,
    /// The auto unroll setting's place in the panel's list.
    pub auto_unroll: u32,
}

/// Reads a [`Query::Conditions`] reply: fields 2 to 6 (from 0) are the force, the blade offset,
/// the vector quality, the smoothing and auto unroll. The reply must have at least 8 fields.
pub fn parse_conditions(reply: &[u8]) -> Result<Conditions, Error> {
    const WHAT: &str = "settings";
    let f = at_least(reply, 8, WHAT)?;
    let blade_offset_um = number(&f, 3, WHAT)?;
    Ok(Conditions {
        force_g: number(&f, 2, WHAT)?,
        blade_offset_um,
        blade_offset: BladeOffset::from_um(blade_offset_um),
        vector_quality: number(&f, 4, WHAT)?,
        smoothing: number(&f, 5, WHAT)?,
        auto_unroll: number(&f, 6, WHAT)?,
    })
}

/// Reads a [`Query::Model`] reply: field 2 (from 0), trimmed. The reply must have at least 4
/// fields, and the name must not be empty.
pub fn parse_model(reply: &[u8]) -> Result<String, Error> {
    let f = at_least(reply, 4, "model")?;
    let name = f[2].trim();
    if name.is_empty() {
        return Err(Error::Invalid("the model reply names no model".into()));
    }
    Ok(name.to_string())
}

/// The loaded media's size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Media {
    /// Along the feed, mm.
    pub length_mm: f64,
    /// Across the machine, mm.
    pub width_mm: f64,
}

/// Reads a [`Query::Media`] reply: fields 2 and 3 (from 0) are the length and the width in steps.
/// The reply must have at least 4 fields, and neither size may be negative.
pub fn parse_media(reply: &[u8]) -> Result<Media, Error> {
    const WHAT: &str = "media";
    let f = at_least(reply, 4, WHAT)?;
    let length = finite(&f, 2, WHAT)?;
    let width = finite(&f, 3, WHAT)?;
    if length < 0.0 || width < 0.0 {
        return Err(Error::Invalid(format!("the media reply gives a negative size: {length} by {width} steps")));
    }
    Ok(Media { length_mm: length / STEPS_PER_MM, width_mm: width / STEPS_PER_MM })
}

/// The scale factors a [`Query::Scale`] reply reports, as the cutter gives them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub x: f64,
    pub y: f64,
}

/// Reads a [`Query::Scale`] reply: fields 1 and 2 (from 0). The reply must have at least 3
/// fields.
pub fn parse_scale(reply: &[u8]) -> Result<Scale, Error> {
    const WHAT: &str = "scale";
    let f = at_least(reply, 3, WHAT)?;
    Ok(Scale { x: finite(&f, 1, WHAT)?, y: finite(&f, 2, WHAT)? })
}

/// Reads a [`Query::Holder`] reply: field 1 (from 0) is the blade holder's place in the panel's
/// list. The reply must have at least 2 fields.
pub fn parse_holder(reply: &[u8]) -> Result<u8, Error> {
    let f = at_least(reply, 2, "blade holder")?;
    number(&f, 1, "blade holder")
}

#[cfg(test)]
mod tests;
