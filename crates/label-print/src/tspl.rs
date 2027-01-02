//! A label as TSPL commands. Sizes are in mm and the picture is raw bytes in which a 0 bit prints
//! black.

use crate::job::{Job, strips};
use crate::{Bitmap, Options, Stock};

/// The most bytes of a picture in one `BITMAP`, so that a cancel has little left to fill.
const MAX_BITMAP: usize = 16_384;
/// Ends a command line received in part and clears the picture.
const CLEAR: &[u8] = b"\r\nCLS\r\n";

/// `mm` with at most two digits after the point.
fn mm(mm: f64) -> String {
    format!("{} mm", (mm * 100.0).round() / 100.0)
}

/// The commands that print `label`. The blank rows above and below the picture are not sent.
pub(crate) fn job(label: &Bitmap, options: &Options) -> Job {
    let mut out = Job { cancel: CLEAR, ..Job::default() };
    let length = options.length_mm.unwrap_or_else(|| f64::from(label.length()) / options.dots_per_mm());
    out.line(format!("SIZE {},{}", mm(options.width_mm), mm(length)));
    match options.stock {
        Some(Stock::Gap) => out.line(format!("GAP {},{}", mm(options.gap_mm), mm(0.0))),
        Some(Stock::Continuous) => out.line(format!("GAP {},{}", mm(0.0), mm(0.0))),
        None => {}
    }
    if let Some(darkness) = options.darkness {
        out.line(format!("DENSITY {darkness}"));
    }
    // The printer may keep the direction and the reference point that an earlier job set.
    out.line("DIRECTION 0".into());
    out.line("REFERENCE 0,0".into());
    out.line("CLS".into());
    let row_bytes = label.row_bytes();
    for (top, rows) in strips(label, MAX_BITMAP) {
        let head = format!("BITMAP 0,{top},{row_bytes},{},0,", rows.len());
        let name = format!("{head}<{} bytes>", rows.len() * row_bytes);
        out.picture(name, head.as_bytes(), &rows, 0xFF);
        out.bytes.extend_from_slice(b"\r\n");
    }
    out.commit = out.bytes.len();
    out.line(format!("PRINT 1,{}", options.copies));
    out
}
