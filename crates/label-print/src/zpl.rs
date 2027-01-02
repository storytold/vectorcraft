//! A label as a ZPL II format. The picture is sent as graphic fields of hexadecimal digits, which
//! hold no byte that a printer or a port can take for a command.

use crate::job::{Job, strips};
use crate::{Bitmap, Options, Stock};

/// The longest label `^LL` takes, in dots.
pub(crate) const MAX_LENGTH: u32 = 32_000;
/// The most bytes of a picture one `^GF` takes.
const MAX_FIELD: usize = 99_999;
/// Cancels the format that the printer is receiving. Labels that print or wait are left alone.
const CANCEL_FORMAT: &[u8] = b"~JX\r\n";

/// Adds `row` as hexadecimal digits. A comma stands for the blank rest of a row.
fn hex_row(row: &[u8], out: &mut String) {
    let used = row.iter().rposition(|b| *b != 0).map_or(0, |last| last + 1);
    for digit in row.iter().take(used).flat_map(|byte| [byte >> 4, byte & 0x0F]) {
        out.push(char::from_digit(u32::from(digit), 16).unwrap_or('0').to_ascii_uppercase());
    }
    if used < row.len() {
        out.push(',');
    }
}

/// The format that prints `label`. The blank rows above and below the picture are not sent.
pub(crate) fn job(label: &Bitmap, options: &Options) -> Job {
    let mut out = Job { cancel: CANCEL_FORMAT, ..Job::default() };
    if let Some(darkness) = options.darkness {
        out.line(format!("~SD{darkness:02}"));
    }
    out.line("^XA".into());
    if options.darkness.is_some() {
        // The printer adds the `^MD` value that an earlier format set to the one of `~SD`.
        out.line("^MD0".into());
    }
    // The printer keeps the unit, the dot density, the label home, the label shift, the orientation,
    // the mirroring and the justification that an earlier format set. `^JMA` counts only before the
    // first `^FS`.
    out.line("^MUD".into());
    out.line("^JMA".into());
    match options.stock {
        Some(Stock::Gap) => out.line("^MNY".into()),
        Some(Stock::Continuous) => out.line("^MNN".into()),
        None => {}
    }
    out.line(format!("^PW{}", label.width()));
    out.line(format!("^LL{}", label.length()));
    out.line("^LH0,0".into());
    out.line("^LS0".into());
    out.line("^PON".into());
    out.line("^PMN".into());
    out.line("^FWN,0".into());
    let row_bytes = label.row_bytes();
    for (top, rows) in strips(label, MAX_FIELD) {
        let total = rows.len() * row_bytes;
        let head = format!("^FO0,{top}^GFA,{total},{total},{row_bytes},");
        let mut digits = String::new();
        for row in &rows {
            hex_row(row, &mut digits);
        }
        out.bytes.extend_from_slice(format!("{head}{digits}^FS\r\n").as_bytes());
        out.transcript.push(format!("{head}<{} digits>^FS", digits.len()));
    }
    out.commit = out.bytes.len();
    out.line(format!("^PQ{}", options.copies));
    out.line("^XZ".into());
    out
}
