//! Arrowheads: the art of an `ArrowPath` record, which a stroke names for each of its ends.

use crate::model::{Subpath, subpath};
use crate::records::Node3;

/// Widths of the line in one unit of arrowhead art. The exact number is not confirmed: the line ends
/// that could be measured fit 3.5 to 4. The common triangle is one unit across, so 4 also makes it as
/// wide as VectorCraft's own arrowheads.
const LINE_WIDTHS: f64 = 4.0;

/// Kinds 1 and 2 store the shapes of kinds 5 and 6 this many times larger.
const OLDER_UNITS: f64 = 12.0;

/// The art of one `ArrowPath` record, in FreeHand's y-up units. It points along +x, and the line it
/// ends runs along y = 0 from the left to 0, 0.
#[derive(Debug)]
pub(crate) struct ArrowRec {
    pub nodes: Vec<Node3>,
    /// 1 and 5 are filled, and 2 and 6 are stroked.
    pub kind: u16,
}

/// An arrowhead, filled with the color of its line. Lengths are widths of that line. The end of the
/// line is at 0, 0, x points away from the line, and y points to the right of that direction.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrowhead {
    pub outline: Subpath,
}

impl ArrowRec {
    /// The arrowhead this art draws, `None` when it has no outline, or why it is left off.
    pub(crate) fn head(&self) -> Result<Option<Arrowhead>, &'static str> {
        if self.nodes.is_empty() {
            return Ok(None);
        }
        let scale = match self.kind {
            5 => LINE_WIDTHS,
            1 => LINE_WIDTHS / OLDER_UNITS,
            2 | 6 => return Err("arrowheads drawn as an outline were left off"),
            _ => return Err("arrowheads of an unknown kind were left off"),
        };
        // The art is filled, so it is closed whatever its own flag says.
        let outline = subpath(&self.nodes, true).map_err(|_| "arrowheads past the safety limit were left off")?;
        let Some(mut outline) = outline.filter(|sub| !sub.cubics.is_empty()) else { return Ok(None) };
        for p in std::iter::once(&mut outline.start).chain(outline.cubics.iter_mut().flatten()) {
            *p = [p[0] * scale, -p[1] * scale];
        }
        Ok(Some(Arrowhead { outline }))
    }
}
