//! A label as ESC/POS raster pictures (`GS v 0`), which receipt printers and many small thermal
//! printers read. The language has no label size, darkness or copies: the picture is as long as the
//! label, and it is sent once for each copy.

use crate::job::Job;
use crate::{Bitmap, Options};

/// Resets the printer, which also drops what it holds unprinted.
const RESET: &[u8] = &[0x1B, 0x40];
/// Feeds three lines, so that the picture clears the edge where the paper tears.
const FEED: &[u8] = &[0x1B, 0x64, 3];
/// The rows in one picture command: a printer with a small buffer prints each before the next.
const MAX_ROWS: usize = 128;

/// The commands that print `label`.
pub(crate) fn job(label: &Bitmap, options: &Options) -> Job {
    let mut out = Job { cancel: RESET, ..Job::default() };
    out.binary("ESC @".into(), RESET);
    let rows: Vec<&[u8]> = label.rows().collect();
    let [width_low, width_high, ..] = label.row_bytes().to_le_bytes();
    for _ in 0..options.copies {
        for strip in rows.chunks(MAX_ROWS) {
            let [rows_low, rows_high, ..] = strip.len().to_le_bytes();
            let head = [0x1D, 0x76, 0x30, 0, width_low, width_high, rows_low, rows_high];
            let name = format!("GS v 0 0 {} {} <{} bytes>", label.row_bytes(), strip.len(), strip.len() * label.row_bytes());
            out.picture(name, &head, strip, 0);
        }
        out.binary("ESC d 3".into(), FEED);
    }
    out.commit = out.bytes.len();
    out
}
