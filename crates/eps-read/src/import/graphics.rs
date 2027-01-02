//! The graphics state and the operators that draw: coordinates, paths, colours, painting,
//! clipping and shadings. Painted paths become document objects as they are drawn ([`Out`]).

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Vec2};
use kurbo::{Circle, Line, ParamCurve, ParamCurveNearest, PathEl, Shape};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::clipnest::{Clip, Drawn, MAX_NEST, deep_clips};
use vectorcraft_doc::pattern::PatternDef;
use vectorcraft_doc::stroke_geometry::stretched::MAX_OUTLINED;
pub(super) use vectorcraft_doc::stroke_geometry::stretched::{HAIRLINE, LINE_OUTLINE, STROKED_FILL};
use vectorcraft_doc::{Appearance, AppearanceItem, Dash, Document, FillLayer, LineCap, LineJoin, Node, NodeId, NodeKind, OpacityMask, StrokeLayer};

use super::cid::Unsure;
use super::interp::{Interp, MAX_GSAVE, Spare, matrix_obj};
use super::obj::{Counted, DictRef, Key, Live, Obj, Op, PsError, Res, Shared, clamp_between, ps_err};
use super::text::{MISSING_CID_FONT, NEAR_CMAP, NO_NOTDEF, OTHER_OUTLINES, UNMAPPED_CMAP, UNREAD_CMAP};

mod ops;
mod paint;
mod path;
mod state;
mod strips;
mod transfer;

#[cfg(test)]
pub(crate) use paint::{TILINGS_COMPARED, tilings_compared};
pub(crate) use paint::{collapse, ends_key, spot_bytes};
pub(crate) use state::{ColorCounts, GState, Out, Space, Table, paint_bytes, process};
pub(crate) use strips::merge_strips;
pub(crate) use transfer::{Shown, TRANSFER_UNREAD, Tones};

/// Most objects each chunk of a file makes ([`Chunks::of_art`](vectorcraft_doc::source::Chunks::of_art)).
const MAX_NODES: usize = 1 << 20;
/// About the memory (bytes) an object takes without its path, and an element of its path.
const NODE_MEMORY: u64 = 1 << 10;
const ELEMENT_MEMORY: u64 = 64;
/// Objects reaching further than this from the page (points) come from damaged coordinates and
/// are left out.
const LIMIT: f64 = 1e6;
/// Most inks a `DeviceN` space has (PostScript's own limit).
const MAX_INKS: usize = 32;
/// Most entries a dash pattern has: the most elements an array has in a typical PostScript
/// implementation (PLRM 3rd ed., Table B.1).
const MAX_DASH_ENTRIES: usize = 65_535;
/// Most entries an indexed colour space's table has.
const MAX_HIVAL: usize = 4095;
/// Most elements the current path may have.
pub(crate) const MAX_PATH: usize = 1 << 20;
/// Most path elements drawn for each chunk of a file (each object's clips and groups counting as elements too, and
/// the outlines of lines, of which there are at most a quarter as many: [`MAX_OUTLINED`]).
const MAX_DRAWN: usize = 1 << 24;
/// Samples taken of a shading function that isn't a plain interpolation, or whose colours aren't
/// because of the tint transform of its inks.
const SHADING_SAMPLES: usize = 32;
/// What one file's gradients in several inks may spend on the colours between their stops, apart
/// from the budget of the program: past it, they keep only their own stops, with a warning.
const CURVE_BUDGET: Spare = Spare { ops: 5_000_000, memory: 1 << 26 };
/// What the transfer functions of one file's images may spend, apart from the budget of the program:
/// past it, the images keep the values of their samples, with a warning.
const TRANSFER_BUDGET: Spare = Spare { ops: 10_000_000, memory: 1 << 26 };
/// What working out the areas that one file's art and its clips have in common may take, apart from the budget of the
/// program: past it, art that goes through the bounds they share counts as shown ([`Interp::cut`]).
const CUT_BUDGET: u64 = 10_000_000;
/// Most bounds of a stitched linear function that become a gradient's stops (two where the pieces
/// don't meet): past it, the function is sampled like any other (each stop evaluates the whole
/// function).
const MAX_STITCH_STOPS: usize = 1024;
/// Most functions one evaluation of a shading's function visits: the function itself, each entry
/// of an array of functions and, in each stitching function, the piece that applies to the input.
/// For every shading type, the `Function` entry is one function dictionary or an array of one for
/// each color component (PLRM 3rd ed., Tables 4.12 to 4.17; a type 7 shading has the entries of
/// type 6). The reader allows at most [`MAX_INKS`] components, and the depth limit allows each
/// entry a chain of at most 8 functions.
const MAX_FUNCTION_VISITS: usize = 1 + MAX_INKS * 8;
/// Work one function costs against the operation budget each time it is evaluated: about as much
/// as 8 operations (measured).
const FUNCTION_OPS: u64 = 8;

pub(super) const FAR_AWAY: &str = "objects far outside the page were left out";
pub(super) const TOO_MUCH: &str = "the file draws more than VectorCraft reads: the rest was left out";
pub(super) const NO_MEMORY_FOR_ART: &str = "there is not enough memory for all the file draws: the rest was left out";
const NESTED_PATTERNS: &str = "patterns nested too deeply are filled with mid-grey";
/// Deepest patterns and glyph procedures drawn inside each other's art.
pub(crate) const MAX_APART: u32 = 8;
const UNKNOWN_FUNCTIONS: &str = "shadings whose functions are of an unknown type are filled with their middle colour";
pub(super) const UNKNOWN_SHADINGS: &str = "shadings of an unknown type were left out";
pub(super) const CURVES_CUT: &str = "gradients in several inks may differ in color between their stops";
