//! Tests for the label's layout, its dots and the three languages. Each language has a reader here,
//! written from the forms its manual gives, that turns a job back into the labels a printer prints.

use std::collections::BTreeSet;

use super::*;

type Dots = BTreeSet<(u32, u32)>;

/// A label as a printer that read a job prints it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Printed {
    width: u32,
    length: u32,
    copies: u32,
    dots: Dots,
}

/// A label of `width` × `length` dots with the black `dots`.
fn label(width: u32, length: u32, dots: &[(u32, u32)]) -> Bitmap {
    let mut out = Bitmap::blank(width, length);
    for (x, y) in dots {
        out.set(*x, *y);
    }
    out
}

fn dots_of(label: &Bitmap) -> Dots {
    (0..label.length()).flat_map(|y| (0..label.width()).map(move |x| (x, y))).filter(|(x, y)| label.dot(*x, *y)).collect()
}

/// The set bits of `row`, whose first byte is the leftmost, at the row `y`.
fn bits(row: &[u8], y: u32) -> impl Iterator<Item = (u32, u32)> {
    row.iter().enumerate().flat_map(move |(i, byte)| (0..8).filter(move |bit| byte & (0x80 >> bit) != 0).map(move |bit| (i as u32 * 8 + bit, y)))
}

/// The options of a label of `width` × `length` dots on a head of 8 dots per mm.
fn options(language: Language, width: u32, length: u32) -> Options {
    Options { language, width_mm: f64::from(width) / 8.0, length_mm: Some(f64::from(length) / 8.0), ..Options::default() }
}

/// The whole numbers of `text`; `None` when one is missing, as in a command that was cut off.
fn numbers(text: &str) -> Option<Vec<u32>> {
    text.split(',').map(|n| n.trim().parse().ok()).collect()
}

/// Reads TSPL: lines that end in CR LF, and `BITMAP x,y,width bytes,height,mode,` with raw bytes in
/// which a 0 bit is black (TSPL manual, PDF pages 19 and 85 to 87). `SIZE` is in mm.
fn read_tspl(mut rest: &[u8]) -> Vec<Printed> {
    let (mut out, mut now) = (Vec::new(), Printed::default());
    while !rest.is_empty() {
        if rest.starts_with(b"BITMAP ") {
            let data = rest.iter().enumerate().filter(|(_, b)| **b == b',').nth(4).unwrap().0 + 1;
            // Without the comma before the data.
            let head = numbers(std::str::from_utf8(&rest[7..data - 1]).unwrap()).unwrap();
            let [left, top, width, height, mode] = head[..] else { panic!("BITMAP takes five numbers: {head:?}") };
            assert_eq!(mode, 0, "the mode that overwrites");
            let end = data + (width * height) as usize;
            for (y, row) in (top..).zip(rest[data..end].chunks(width as usize)) {
                let black: Vec<u8> = row.iter().map(|b| !b).collect();
                now.dots.extend(bits(&black, y).map(|(x, y)| (left + x, y)));
            }
            // The end of the line that follows the data reads as an empty line.
            rest = &rest[end..];
            continue;
        }
        let end = rest.windows(2).position(|pair| pair == b"\r\n").expect("each command line ends in CR LF");
        let line = String::from_utf8_lossy(&rest[..end]).into_owned();
        rest = &rest[end + 2..];
        match line.trim().split_once(' ').unwrap_or((line.trim(), "")) {
            ("SIZE", sides) => {
                // A command that was cut off has no two sizes, and the printer ignores it.
                let mm: Option<Vec<f64>> = sides.split(',').map(|s| s.strip_suffix(" mm")?.parse().ok()).collect();
                if let Some([width, length]) = mm.as_deref() {
                    (now.width, now.length) = ((width * 8.0).round() as u32, (length * 8.0).round() as u32);
                }
            }
            ("CLS", _) => now.dots.clear(),
            ("PRINT", count) => {
                let Some(&[1, copies]) = numbers(count).as_deref() else { panic!("PRINT sets,copies: {count}") };
                out.push(Printed { copies, ..now.clone() });
            }
            _ => {}
        }
    }
    out
}

/// Reads ZPL: a command begins at a caret or a tilde, also inside the digits of `^GFA,bytes,bytes,
/// bytes a row,` (ZPL guide, PDF page 215). `~JX` drops the format being read (page 280).
fn read_zpl(bytes: &[u8]) -> Vec<Printed> {
    read_zpl_after("", bytes)
}

/// [`read_zpl`] on a printer that keeps the settings of the commands `before`, as the ZPL guide says
/// of each: `^MUM` measures in mm of 8 dots (PDF page 312), `^JMB` draws each dot twice as large (269),
/// `^LS4` moves fields 4 dots to the left, `^FWN,1` puts fields to the left of their origin (201 and
/// 208), and `^POI` and `^PMY` turn and mirror the label (322 and 319). `^JM` counts only before the
/// first `^FS`.
fn read_zpl_after(before: &str, bytes: &[u8]) -> Vec<Printed> {
    let text = std::str::from_utf8(bytes).expect("ZPL is text");
    let text = &*format!("{before}{text}");
    let (mut out, mut format, mut origin) = (Vec::new(), None::<Printed>, (0, 0));
    let (mut unit, mut size, mut shift) = (1u32, 1u32, 0u32);
    let (mut to_the_left, mut turned, mut mirrored, mut ended) = (false, false, false, false);
    let starts: Vec<usize> = text.match_indices(['^', '~']).map(|(at, _)| at).collect();
    for (i, at) in starts.iter().enumerate() {
        let command = text[*at..starts.get(i + 1).copied().unwrap_or(text.len())].trim_end();
        let (name, rest) = command.split_at_checked(3).unwrap_or((command, ""));
        match (name, &mut format) {
            ("^XA", _) => (format, ended) = (Some(Printed { copies: 1, ..Printed::default() }), false),
            ("~JX", _) => format = None,
            ("^XZ", _) => out.extend(format.take()),
            ("^MU", _) => unit = if rest == "M" { 8 } else { 1 },
            ("^JM", _) if !ended => size = if rest == "B" { 2 } else { 1 },
            ("^LS", _) => shift = rest.parse().unwrap_or_default(),
            ("^FW", _) => to_the_left = rest.ends_with(",1"),
            ("^PO", _) => turned = rest == "I",
            ("^PM", _) => mirrored = rest == "Y",
            ("^FS", _) => ended = true,
            ("^PW", Some(f)) => f.width = unit * rest.parse::<u32>().unwrap_or(0),
            ("^LL", Some(f)) => f.length = unit * rest.parse::<u32>().unwrap_or(0),
            ("^PQ", Some(f)) => f.copies = rest.parse().unwrap_or_default(),
            ("^FO", _) => origin = if let Some(&[x, y]) = numbers(rest).as_deref() { (unit * x, unit * y) } else { (0, 0) },
            ("^GF", Some(f)) => {
                let mut field = Dots::new();
                read_graphic(rest, (0, 0), &mut field);
                // Only the picture's own dots are placed, each at the settings that hold now.
                f.dots.extend(field.into_iter().map(|(x, y)| {
                    let (x, y) = ((origin.0 + size * x).wrapping_sub(shift), origin.1 + size * y);
                    let x = if to_the_left { x.wrapping_sub(f.width) } else { x };
                    (if turned || mirrored { f.width.wrapping_sub(x + 1) } else { x }, if turned { f.length.wrapping_sub(y + 1) } else { y })
                }));
            }
            _ => {}
        }
    }
    out
}

/// The dots of `A,bytes,bytes,bytes a row,digits` at `origin`. A comma fills the row with white.
fn read_graphic(field: &str, origin: (u32, u32), dots: &mut Dots) {
    let parts: Vec<&str> = field.splitn(5, ',').collect();
    let ["A", sent, total, row, digits] = parts[..] else { return };
    let (sent, total, row): (usize, usize, usize) = (sent.parse().unwrap(), total.parse().unwrap(), row.parse().unwrap());
    assert!(sent == total && total <= 99_999, "one field holds {total} bytes");
    let mut nibbles: Vec<u8> = Vec::new();
    for digit in digits.chars() {
        match digit.to_digit(16) {
            Some(n) => nibbles.push(n as u8),
            None => nibbles.resize((nibbles.len() / (row * 2) + 1) * row * 2, 0),
        }
    }
    let data: Vec<u8> = nibbles.chunks(2).map(|pair| pair[0] << 4 | pair.get(1).copied().unwrap_or(0)).collect();
    assert!(data.len() <= total, "the digits fill at most the bytes the field names");
    for (y, row) in (origin.1..).zip(data.chunks(row)) {
        dots.extend(bits(row, y).map(|(x, y)| (origin.0 + x, y)));
    }
}

/// Reads ESC/POS: `1B 40` resets, `1D 76 30 m xL xH yL yH` prints a picture of xL + xH × 256 bytes
/// by yL + yH × 256 rows, in which a 1 bit is black, and `1B 64 n` feeds.
fn read_escpos(mut rest: &[u8]) -> Vec<Printed> {
    let (mut out, mut now) = (Vec::new(), Printed { copies: 1, ..Printed::default() });
    while !rest.is_empty() {
        match rest {
            [0x1B, 0x40, after @ ..] => {
                now = Printed { copies: 1, ..Printed::default() };
                rest = after;
            }
            [0x1D, 0x76, 0x30, 0, xl, xh, yl, yh, after @ ..] => {
                let (width, rows) = (usize::from(*xl) + usize::from(*xh) * 256, usize::from(*yl) + usize::from(*yh) * 256);
                let (data, after) = after.split_at(width * rows);
                for (y, row) in (now.length..).zip(data.chunks(width)) {
                    now.dots.extend(bits(row, y));
                }
                now.width = width as u32 * 8;
                now.length += rows as u32;
                rest = after;
            }
            [0x1B, 0x64, _, after @ ..] => {
                out.push(std::mem::replace(&mut now, Printed { copies: 1, ..Printed::default() }));
                rest = after;
            }
            other => panic!("no command starts with {:02X?}", &other[..other.len().min(8)]),
        }
    }
    out
}

fn read(language: Language, bytes: &[u8]) -> Vec<Printed> {
    match language {
        Language::Tspl => read_tspl(bytes),
        Language::Zpl => read_zpl(bytes),
        Language::EscPos => read_escpos(bytes),
    }
}

/// The labels that a job for `label` prints, as a reader gives them.
fn prints(language: Language, label: &Bitmap, copies: u32) -> Vec<Printed> {
    let printed = Printed { width: label.width(), length: label.length(), copies, dots: dots_of(label) };
    if language == Language::EscPos {
        let whole_bytes = Printed { width: label.width().next_multiple_of(8), copies: 1, ..printed };
        vec![whole_bytes; copies as usize]
    } else {
        vec![printed]
    }
}

#[test]
fn each_language_prints_the_dots_of_the_label() {
    // The width is no multiple of 8, the art starts below blank rows, and the picture takes more
    // than one command in each language.
    let marks = [(0, 5), (7, 5), (8, 6), (1596, 7), (1, 130), (800, 300), (1596, 629)];
    let tall = label(1597, 640, &marks);
    for language in Language::ALL {
        let options = Options { copies: 2, ..options(language, 1597, 640) };
        let job = job(&tall, &options).unwrap();
        assert_eq!(read(language, job.bytes()), prints(language, &tall, 2), "{language:?}");
        let pictures = job.transcript().iter().filter(|line| ["BITMAP", "^FO", "GS v 0"].iter().any(|name| line.starts_with(name))).count();
        assert!(pictures > 1, "{language:?} sends the picture in parts: {pictures}");
    }
}

#[test]
fn a_small_label_is_written_in_the_forms_of_the_manuals() {
    let dot = label(24, 24, &[(9, 2)]);
    // SIZE, GAP, DENSITY, DIRECTION, REFERENCE, CLS, BITMAP and PRINT: TSPL manual, PDF pages 19, 34,
    // 35, 36, 85 and 49. The dot is the 0 bit of the second byte.
    let mut tspl = b"SIZE 3 mm,3 mm\r\nDIRECTION 0\r\nREFERENCE 0,0\r\nCLS\r\nBITMAP 0,2,3,1,0,".to_vec();
    tspl.extend_from_slice(&[0xFF, 0xBF, 0xFF]);
    tspl.extend_from_slice(b"\r\nPRINT 1,1\r\n");
    // ZPL guide, PDF pages 215 (^GF), 319 (^PM) and 322 (^PO).
    let zpl =
        b"^XA\r\n^MUD\r\n^JMA\r\n^PW24\r\n^LL24\r\n^LH0,0\r\n^LS0\r\n^PON\r\n^PMN\r\n^FWN,0\r\n^FO0,2^GFA,3,3,3,0040,^FS\r\n^PQ1\r\n^XZ\r\n".to_vec();
    let mut escpos = vec![0x1B, 0x40, 0x1D, 0x76, 0x30, 0, 3, 0, 24, 0];
    escpos.extend((0..72).map(|i| if i == 7 { 0x40 } else { 0 }));
    escpos.extend_from_slice(&[0x1B, 0x64, 3]);
    for (language, bytes) in [(Language::Tspl, tspl), (Language::Zpl, zpl), (Language::EscPos, escpos)] {
        assert_eq!(job(&dot, &options(language, 24, 24)).unwrap().bytes(), bytes, "{language:?}");
    }
}

#[test]
fn a_zpl_label_comes_out_right_whatever_an_earlier_format_set() {
    let marks = label(24, 24, &[(9, 2), (20, 11)]);
    let job = job(&marks, &options(Language::Zpl, 24, 24)).unwrap();
    for before in ["^MUM", "^JMB", "^LS4", "^FWN,1", "^POI", "^PMY"] {
        let spoiled = "^XA^PW24^LL24^FO1,1^GFA,3,3,3,0040,^FS^XZ";
        assert_ne!(read_zpl_after(before, spoiled.as_bytes()), read_zpl(spoiled.as_bytes()), "{before} changes a label that leaves it");
        assert_eq!(read_zpl_after(before, job.bytes()), prints(Language::Zpl, &marks, 1), "{before}");
    }
}

#[test]
fn darkness_stock_and_copies_are_sent_only_when_they_are_set() {
    let dot = label(24, 24, &[(0, 0)]);
    let rows: [(Language, Option<Stock>, &[&str]); _] = [
        (Language::Tspl, Some(Stock::Gap), &["SIZE 3 mm,3 mm", "GAP 2.5 mm,0 mm", "DENSITY 5", "PRINT 1,3"]),
        (Language::Tspl, Some(Stock::Continuous), &["SIZE 3 mm,3 mm", "GAP 0 mm,0 mm", "DENSITY 5", "PRINT 1,3"]),
        // `^MD0` counts inside the format, which `^XA` starts.
        (Language::Zpl, Some(Stock::Gap), &["~SD05", "^XA", "^MD0", "^MNY", "^PQ3"]),
        (Language::Zpl, Some(Stock::Continuous), &["~SD05", "^XA", "^MD0", "^MNN", "^PQ3"]),
    ];
    let settings = ["SIZE", "GAP", "DENSITY", "PRINT", "~SD", "^XA", "^MD", "^MN", "^PQ"];
    let found = |options: &Options| -> Vec<String> {
        job(&dot, options).unwrap().transcript().iter().filter(|line| settings.iter().any(|s| line.starts_with(s))).cloned().collect()
    };
    for (language, stock, expected) in rows {
        let set = Options { stock, gap_mm: 2.5, darkness: Some(5), copies: 3, ..options(language, 24, 24) };
        assert_eq!(found(&set), expected, "{language:?} {stock:?}");
    }
    assert_eq!(found(&options(Language::Tspl, 24, 24)), ["SIZE 3 mm,3 mm", "PRINT 1,1"]);
    assert_eq!(found(&options(Language::Zpl, 24, 24)), ["^XA", "^PQ1"]);
}

#[test]
fn a_job_dropped_at_any_byte_prints_nothing_and_leaves_the_printer_ready() {
    let first = label(25, 40, &[(0, 3), (24, 20), (12, 39)]);
    let second = label(25, 40, &[(5, 5)]);
    for language in Language::ALL {
        let options = options(language, 25, 40);
        let (canceled, next) = (job(&first, &options).unwrap(), job(&second, &options).unwrap());
        // ESC/POS prints a picture as it arrives, so its job has no end that holds the print back.
        let holds_back = language != Language::EscPos;
        assert_eq!(canceled.commit() < canceled.bytes().len(), holds_back, "{language:?}");
        for sent in 0..=canceled.commit() {
            let stream = [&canceled.bytes()[..sent], &canceled.drop_rest(sent), next.bytes()].concat();
            let printed = read(language, &stream);
            let expected = prints(language, &second, 1);
            if holds_back {
                assert_eq!(printed, expected, "{language:?} canceled after {sent} bytes");
            } else {
                assert_eq!(printed.last(), expected.last(), "{language:?} canceled after {sent} bytes");
            }
        }
        // Other labels in the printer are left alone.
        assert!(!String::from_utf8_lossy(&canceled.drop_rest(1)).contains("~JA"), "{language:?}");
    }
}

#[test]
fn the_layout_gives_the_dots_of_the_label_and_the_scale_of_the_art() {
    let base = Options::default();
    let sized = |width_mm: f64, length_mm: Option<f64>| Options { width_mm, length_mm, ..base.clone() };
    let inch = 72.0;
    let rows = [
        // A label of 50 × 30 mm at 8 dots per mm, as the TSPL manual counts 203 dpi (PDF page 19).
        (sized(50.0, Some(30.0)), (inch, inch), (400, 240, 240.0 / inch)),
        (Options { dpi: 300.0, ..sized(50.0, Some(30.0)) }, (inch, inch), (600, 360, 360.0 / inch)),
        (Options { dpi: 600.0, ..sized(50.0, Some(30.0)) }, (inch, inch), (1200, 720, 720.0 / inch)),
        (Options { dpi: 254.0, ..sized(50.0, Some(30.0)) }, (inch, inch), (500, 300, 300.0 / inch)),
        // As long as the picture, also when it is turned.
        (sized(50.0, None), (2.0 * inch, inch), (400, 200, 200.0 / inch)),
        (Options { turn: Turn::Right, ..sized(50.0, None) }, (2.0 * inch, inch), (400, 800, 400.0 / inch)),
        (Options { size: Size::Actual, ..sized(50.0, None) }, (inch, inch), (400, 203, 203.2 / inch)),
        // A tiny object is not drawn larger than 64 dots a point.
        (sized(50.0, Some(30.0)), (0.01, 0.01), (400, 240, 64.0)),
    ];
    for (options, (width, height), (label_width, length, scale)) in rows {
        let layout = options.layout(width, height).unwrap();
        assert_eq!((layout.width, layout.length), (label_width, length), "{options:?}");
        assert!((layout.scale - scale).abs() < 1e-9, "{options:?}: {} is not {scale}", layout.scale);
    }
}

#[test]
fn settings_out_of_range_and_art_that_does_not_fit_are_refused() {
    let base = Options::default();
    let zpl = Options { language: Language::Zpl, ..base.clone() };
    let escpos = Options { language: Language::EscPos, ..base.clone() };
    let inch = (72.0, 72.0);
    let rows = [
        (Options { dpi: 99.9, ..base.clone() }, inch, Error::Dpi),
        (Options { dpi: f64::NAN, ..base.clone() }, inch, Error::Dpi),
        (Options { width_mm: 2.9, ..base.clone() }, inch, Error::Width),
        (Options { width_mm: 1e308, ..base.clone() }, inch, Error::Width),
        (Options { length_mm: Some(-1.0), ..base.clone() }, inch, Error::Length),
        (Options { length_mm: Some(2000.1), ..base.clone() }, inch, Error::Length),
        (Options { gap_mm: 0.0, ..base.clone() }, inch, Error::Gap),
        (Options { copies: 0, ..base.clone() }, inch, Error::Copies),
        (Options { copies: 1001, ..base.clone() }, inch, Error::Copies),
        (Options { darkness: Some(16), ..base.clone() }, inch, Error::Darkness(0, 15)),
        (Options { darkness: Some(31), ..zpl.clone() }, inch, Error::Darkness(0, 30)),
        (Options { darkness: Some(1), ..escpos.clone() }, inch, Error::NoDarkness),
        (Options { stock: Some(Stock::Gap), ..escpos }, inch, Error::NoStock),
        (base.clone(), (0.0, 72.0), Error::NoArt),
        (base.clone(), (72.0, f64::INFINITY), Error::NoArt),
        (Options { size: Size::Actual, width_mm: 25.0, ..base.clone() }, inch, Error::TooLarge { art_width: 25.4, art_length: 25.4 }),
        (Options { length_mm: Some(2000.0), dpi: 600.0, ..zpl }, inch, Error::TooLong { dots: 48_000, most: 32_000 }),
        // A hairline as long as the page would be a label without end.
        (base.clone(), (0.01, 7200.0), Error::TooManyDots),
        (Options { width_mm: 2000.0, length_mm: Some(2000.0), dpi: 600.0, ..base.clone() }, inch, Error::TooManyDots),
        // A picture is drawn with at least a hundredth of a dot for a point: 40,000 pt on 400 dots.
        (base.clone(), (40_001.0, 72.0), Error::TooSmallScale),
    ];
    assert_eq!(base.layout(40_000.0, 72.0).map(|l| l.width), Ok(400));
    for (options, (width, height), error) in rows {
        // As text, since the sizes that an error names are rounded there.
        assert_eq!(options.layout(width, height).unwrap_err().to_string(), error.to_string(), "{options:?}");
    }
    assert_eq!(job(&label(24, 24, &[]), &base), Err(Error::Blank));
    let receipt = label(8000, 8000, &[(0, 0)]);
    assert_eq!(job(&receipt, &Options { language: Language::EscPos, copies: 9, ..base }), Err(Error::TooManyCopies));
}

#[test]
fn a_picture_is_turned_clockwise_and_placed_in_the_middle() {
    // A black pixel at the top left of a picture of 3 × 2.
    let art = Gray::new(3, 2, vec![0, 255, 255, 255, 255, 255]).unwrap();
    let rows = [(0.0, (3, 2), (0, 0)), (90.0, (2, 3), (1, 0)), (180.0, (3, 2), (2, 1)), (270.0, (2, 3), (0, 2))];
    for (degrees, (width, length), dot) in rows {
        let turn = Turn::from_degrees(degrees).unwrap();
        let exact = picture(&art, &Layout { width, length, scale: 1.0 }, turn, DEFAULT_THRESHOLD);
        assert_eq!(dots_of(&exact), Dots::from([dot]), "{degrees}");
        // Three dots more on each side, and one row or column less than fits.
        let larger = picture(&art, &Layout { width: width + 6, length: length + 7, scale: 1.0 }, turn, DEFAULT_THRESHOLD);
        assert_eq!(dots_of(&larger), Dots::from([(dot.0 + 3, dot.1 + 3)]), "{degrees}");
        let smaller = picture(&art, &Layout { width: 1, length: 1, scale: 1.0 }, turn, DEFAULT_THRESHOLD);
        assert_eq!(smaller.black(), u64::from(degrees == 0.0), "{degrees}");
    }
    // Nothing prints outside the label, however far.
    let full = label(16, 2, &[(0, 0), (15, 1)]);
    assert!(full.dot(15, 1) && !full.dot(16, 0) && !full.dot(0, 2) && !full.dot(0, 1 << 31));
    assert_eq!(Turn::from_degrees(45.0), None);
    assert_eq!(Turn::from_degrees(f64::NAN), None);
}

#[test]
fn pixels_darker_than_the_threshold_print() {
    let art = Gray::new(4, 1, vec![0, 127, 128, 255]).unwrap();
    let layout = Layout { width: 4, length: 1, scale: 1.0 };
    for (threshold, black) in [(1, 1), (127, 1), (128, 2), (129, 3), (255, 3)] {
        assert_eq!(picture(&art, &layout, Turn::None, threshold).black(), black, "{threshold}");
    }
    assert_eq!(Gray::new(4, 1, vec![0; 3]), None);
}
