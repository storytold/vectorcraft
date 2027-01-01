//! Data the program reads: from itself (`currentfile`) through decoding filters, and images
//! sampled from it, from strings or from procedures.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use craft_geom::Affine;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::cmyk::{Inks, jpeg_components};
use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeId, NodeKind, OpacityMask};

use super::graphics::{ColorCounts, Space, Table, Tones, paint_bytes, process};
use super::interp::{Interp, matrix_of};
use super::lex::{Lexer, find, hex_decode};
use super::obj::{Counted, DictRef, Key, Obj, Op, PsError, Res, Shared, ps_err};
use crate::ps;

mod filters;
mod ops;
mod pixels;

pub(crate) use filters::Stream;
pub(crate) use ops::{IMAGE_UNREAD, LOST_CMYK, LOST_INKS, REDUCED, TOO_LARGE, coarse};
#[cfg(test)]
pub(crate) use ops::{MEASURED, SPLIT, last_split, max_data, measured, with_data_limit};
