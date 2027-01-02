//! Print to a PostScript file: the sheets a print job laid out ([`PrintPage`]), each drawn by the
//! document walk the EPS writer uses, in one DSC-conforming file: a page per sheet with its paper
//! size, the ink and halftone screen of a separation or the inks the output device separates the
//! page into, the flatness, and film negatives.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use craft_geom::{Affine, Rect};
use kurbo::{Shape, Vec2};
use vectorcraft_doc::ink_names::{NameLimit, shortened_name_warnings};
use vectorcraft_doc::{Document, Node};

use crate::colorants::{Colorants, shortened_warnings};
use crate::scene::{Page, Scene};
use crate::{EpsOptions, EpsOutput, Level, comments, ps};

pub(crate) mod fonts;

pub use fonts::PrintFonts;
use fonts::{FontJob, UsedGlyphs};

/// One sheet of a print job (see the PDF writer's print plan for how the spaces relate).
#[derive(Clone, Debug)]
pub struct PrintPage<'a> {
    /// The document the sheet draws: the job's, or a separation's plate.
    pub doc: &'a Document,
    /// The page size in points.
    pub size: (f64, f64),
    /// Drawing space → page space (y down from the top-left corner).
    pub view: Affine,
    /// The part of the drawing space that shows (a tile): art and marks are clipped to it.
    pub window: Option<Rect>,
    /// Document space → drawing space.
    pub place: Affine,
    /// Copies on the sheet: each one's move in drawing space from where [`Self::place`] puts the
    /// art. The art and the marks are drawn once per copy. Empty: one copy, not moved.
    pub copies: &'a [Vec2],
    /// The art drawn, in document space: what lies outside it is left out.
    pub area: Rect,
    /// Printer's marks, in drawing space.
    pub marks: Option<&'a Node>,
    /// A film negative: paper black, ink clear.
    pub negative: bool,
    /// A separation's ink: its name, screen ruling (lpi) and angle (degrees).
    pub ink: Option<(&'a str, f64, f64)>,
}

/// The settings of a whole job.
#[derive(Clone, Debug, Default)]
pub struct PrintJob {
    pub level: Level,
    /// `%%Title`.
    pub title: String,
    /// `%%CreationDate` as Unix seconds (UTC).
    pub created: Option<i64>,
    /// The flatness curves are drawn with (device pixels); `None`: the device's own.
    pub flatness: Option<f64>,
    /// How the type is written: as outlines, or shown through fonts.
    pub fonts: PrintFonts,
    /// How image data is sent.
    pub data: DataFormat,
    /// The inks the output device separates each page into: the pages are composite, in CMYK and
    /// spot inks, and each asks the device for these separations. Empty: the pages print as they
    /// are.
    pub device_inks: Vec<DeviceInk>,
    /// With [`Self::device_inks`], separate CMYK images again as CMYK colors are without Preserve
    /// CMYK Numbers, instead of keeping their ink amounts.
    pub separate_cmyk_images: bool,
}

/// An ink of [`PrintJob::device_inks`].
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInk {
    /// "Cyan", "Magenta", "Yellow", "Black" or a spot swatch's name.
    pub name: String,
    pub spot: bool,
    /// The device makes this ink's separation.
    pub print: bool,
    /// Its halftone screen ruling (lpi) and angle (degrees).
    pub frequency: f64,
    pub angle: f64,
}

impl DeviceInk {
    /// The PostScript name of the ink's colorant in the pages of the document of `colorants`.
    fn colorant(&self, colorants: &Colorants) -> String {
        if self.spot { format!("{} cvn", ps::string(&colorants.name(&self.name, true))) } else { format!("/{}", self.name) }
    }
}

/// A round halftone dot.
const SPOT_FUNCTION: &str = "{dup mul exch dup mul add 1 exch sub}";
/// The keys of a type 5 halftone dictionary that name no colorant's screen: a spot ink with one of
/// these names is written under another ([`Colorants::name`]).
pub(crate) const HALFTONE_KEYS: [&str; 3] = ["Default", "HalftoneType", "HalftoneName"];

/// The page device entries that ask the output device to separate a page into `inks`, named as
/// `colorants` has them (PostScript Language Reference, third edition, 6.2.5): a CMYK device with
/// separations, the spot inks it also has, and the inks it makes plates of, in the order listed.
/// All but `Separations` are LanguageLevel 3 entries, which a Level 2 device can lack. A device's
/// usual policy is to ignore an entry it doesn't know (6.2.7).
fn separation_request(colorants: &Colorants, inks: &[DeviceInk]) -> String {
    let names = |shown: &dyn Fn(&DeviceInk) -> bool| {
        let names: Vec<String> = inks.iter().filter(|i| shown(i)).map(|i| i.colorant(colorants)).collect();
        // One name a line: a page can have many inks, and DSC lines are short.
        names.join("\n")
    };
    format!(
        "\n/Separations true /ProcessColorModel /DeviceCMYK\n/SeparationColorNames [{}]\n/SeparationOrder [{}]\n",
        names(&|i| i.spot),
        names(&|i| i.print)
    )
}

/// A type 5 halftone dictionary with the screen of each of `inks` (PostScript Language Reference,
/// third edition, 7.4.6); a colorant without one takes Black's. `negative` inverts the tones. The
/// screens of spot inks and the default one need a transfer function of their own; a positive
/// process ink keeps the device's.
fn halftone(colorants: &Colorants, inks: &[DeviceInk], negative: bool) -> String {
    let screen = |i: &DeviceInk, spot: bool| {
        let transfer = match (negative, spot) {
            (true, _) => " /TransferFunction {1 exch sub}",
            (false, true) => " /TransferFunction {}",
            (false, false) => "",
        };
        format!("<< /HalftoneType 1 /Frequency {} /Angle {} /SpotFunction {SPOT_FUNCTION}{transfer} >>", ps::num(i.frequency), ps::num(i.angle))
    };
    let mut s = String::from("<< /HalftoneType 5\n");
    for i in inks {
        let _ = writeln!(s, "{} {}", i.colorant(colorants), screen(i, i.spot));
    }
    if let Some(i) = inks.iter().find(|i| i.name == "Black").or(inks.first()) {
        let _ = writeln!(s, "/Default {}", screen(i, true));
    }
    s.push_str(">> sethalftone\n");
    s
}

/// How a PostScript file carries its image data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DataFormat {
    /// ASCII85 text: every byte of the file is 7-bit text.
    #[default]
    Ascii,
    /// The image bytes in counted `%%BeginData` blocks. Reused Level 2 images stay in ASCII85 arrays.
    Binary,
}

/// What reads an image's data in ASCII ([`DataFormat::Ascii`]): the scene writes each image as
/// this procedure, then the data and its `~>` end.
const ASCII_SOURCE: &str = "{ /VCsrc currentfile /ASCII85Decode filter def\n";
/// The end of that procedure, right before the data.
const SOURCE_END: &str = "VCsrc flushfile } exec\n";

/// `program` with the ASCII85 data of each image the scene wrote as raw bytes
/// ([`DataFormat::Binary`]), and whether any was.
fn to_binary(program: &str) -> (Vec<u8>, bool) {
    let mut out = Vec::with_capacity(program.len());
    let mut rest = program;
    let mut any = false;
    while let Some(at) = rest.find(ASCII_SOURCE) {
        // The procedure starts a line (strings escape line ends, so no type can hold it).
        let starts_line = at == 0 || rest.as_bytes().get(at - 1) == Some(&b'\n');
        let tail = &rest[at + ASCII_SOURCE.len()..];
        let converted = tail.find(SOURCE_END).filter(|_| starts_line).and_then(|end| {
            let header = &tail[..end];
            let data_at = end + SOURCE_END.len();
            let after = data_at + ps::ascii85_end(tail.as_bytes().get(data_at..)?)?.end;
            let bytes = ps::ascii85_decode(tail.get(data_at..after)?)?;
            // The line end the ASCII85 writer puts after `~>`.
            let after = after + usize::from(tail.as_bytes().get(after) == Some(&b'\n'));
            // `count string /SubFileDecode`, as Level 2 takes it: the next `count` bytes.
            let mut block = format!("{{ /VCsrc currentfile {} () /SubFileDecode filter def\n", bytes.len()).into_bytes();
            block.extend_from_slice(header.as_bytes());
            block.extend_from_slice(SOURCE_END.as_bytes());
            block.extend_from_slice(&bytes);
            Some((block, after))
        });
        let Some((block, after)) = converted else {
            out.extend_from_slice(&rest.as_bytes()[..at + ASCII_SOURCE.len()]);
            rest = tail;
            continue;
        };
        out.extend_from_slice(&rest.as_bytes()[..at]);
        out.extend_from_slice(format!("%%BeginData: {} Binary Bytes\n", block.len()).as_bytes());
        out.extend_from_slice(&block);
        out.extend_from_slice(b"\n%%EndData\n");
        rest = &tail[after..];
        any = true;
    }
    out.extend_from_slice(rest.as_bytes());
    (out, any)
}

/// The page comment that names the ink of a plate.
const PLATE_COLOR: &str = "%%PlateColor: ";

/// What [`PLATE_COLOR`] calls the ink of each plate of `pages`, by the ink's name: the name as it is,
/// or as a string when it is too long for the line, has characters outside printable ASCII or starts
/// as a string does. A string too long for the line is shortened, to a name of its own
/// ([`NameLimit::shortened`]). Warnings cover the shortened labels of the inks printed by `order`.
fn plate_colors<'a>(pages: &[PrintPage<'a>], order: &[usize]) -> (HashMap<&'a str, String>, Vec<String>) {
    let room = ps::MAX_LINE - PLATE_COLOR.len();
    let plain = |name: &str| name.len() <= room && !name.starts_with('(') && name.bytes().all(|b| (b' '..=b'~').contains(&b));
    let names = || pages.iter().filter_map(|p| p.ink).map(|(name, _, _)| name);
    let limit = NameLimit { bytes: usize::MAX, escaped: room - 2 };
    let shortened = limit.shortened(names());
    let value = |name: &str| if plain(name) { name.to_string() } else { ps::string(shortened.get(name).map_or(name, String::as_str)) };
    let colors = names().map(|name| (name, value(name))).collect();
    let mut seen = HashSet::new();
    let printed = order.iter().filter_map(|&i| pages.get(i)?.ink).map(|(name, _, _)| name);
    let changes = printed.filter(|&name| !plain(name)).filter_map(|name| Some((name, shortened.get(name)?)));
    let changes = changes.filter(|&(name, _)| seen.insert(name));
    let comments = "PostScript's plate comments";
    let warnings = shortened_name_warnings(changes, comments, |_| format!("a line of {comments} holds"));
    (colors, warnings)
}

/// Every number of `a` finite?
fn finite(a: Affine) -> bool {
    a.as_coeffs().iter().all(|v| v.is_finite())
}

/// The program that draws sheet `p` (its page setup and content, without the DSC page comment),
/// and what its walks found. Its type is shown through the job's `fonts`; the page setup defines
/// the fonts it shows, except the ones a Complete job defines in its setup. `plates`: the
/// [`plate_colors`] of the job.
fn sheet(p: &PrintPage, job: &PrintJob, plates: &HashMap<&str, String>, fonts: Option<&RefCell<FontJob>>) -> Result<(String, Vec<Page>), String> {
    let (w, h) = p.size;
    let r = p.area;
    if !(w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0 && [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite())) {
        return Err(format!("page size {w} × {h}"));
    }
    // `moves` holds each copy's move in drawing space; without copies, it holds one zero move.
    let moves = if p.copies.is_empty() { &[Vec2::ZERO][..] } else { p.copies };
    let place_at = |m: Vec2| if m == Vec2::ZERO { p.place } else { Affine::translate(m) * p.place };
    if !finite(p.view) || !moves.iter().all(|m| finite(place_at(*m))) {
        return Err("a page's placement is not finite".into());
    }
    let opts = |region: Rect| EpsOptions { level: job.level, region, ..EpsOptions::default() };
    let art_opts = opts(r);
    // A plate has its separation already.
    let inks = if p.ink.is_none() { job.device_inks.as_slice() } else { &[] };
    let in_rip = !inks.is_empty();
    // The output device makes the plates of a page it separates.
    let composite = p.ink.is_none() && !in_rip;
    let scene = Scene::new(p.doc, &art_opts).on_plate(p.ink.is_some()).on_composite(composite).in_rip(in_rip);
    let art = scene.separating_cmyk_images(in_rip && job.separate_cmyk_images).with_fonts(fonts).placed_by(p.view * p.place).run();
    // The marks' area: the drawing space the page shows (within the tile).
    let paper = Rect::new(0.0, 0.0, w, h);
    let shown = if p.view.determinant().abs() > 1e-12 { p.view.inverse().transform_rect_bbox(paper) } else { paper };
    let shown = p.window.map_or(shown, |t| t.intersect(shown));
    // The marks body is drawn for every copy, so it is generated for the union of the regions
    // the copies show.
    let shown = moves.iter().map(|m| shown - *m).reduce(|a, b| a.union(b)).unwrap_or(shown);
    let marks_opts = opts(shown);
    let marks = |m| Scene::new(p.doc, &marks_opts).on_composite(composite).in_rip(in_rip).with_fonts(fonts).placed_by(p.view).run_node(m);
    let marks = p.marks.map(marks);
    // A canceled read of an image's plates, or one without the memory for them, leaves the art
    // unfinished.
    vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
    if art.no_plate_memory || marks.as_ref().is_some_and(|m| m.no_plate_memory) {
        return Err(vectorcraft_pdf::PdfError::NoPlateMemory.to_string());
    }
    let mut page_fonts = String::new();
    if let Some(f) = fonts.filter(|f| f.borrow().mode != PrintFonts::Complete) {
        let used = used_glyphs(std::iter::once(&art).chain(marks.as_ref()));
        f.borrow_mut().define(&used, &mut page_fonts)?;
    }
    let mut s = String::with_capacity(art.body.len() + art.setup.len() + 1024);
    let (wi, hi) = (w.ceil() as i64, h.ceil() as i64);
    let _ = writeln!(s, "%%PageBoundingBox: 0 0 {wi} {hi}");
    if let Some(color) = p.ink.and_then(|(name, _, _)| plates.get(name)) {
        let _ = writeln!(s, "{PLATE_COLOR}{color}");
    }
    s.push_str("%%BeginPageSetup\n");
    let colorants = Colorants::new(p.doc);
    let request = if in_rip { separation_request(&colorants, inks) } else { String::new() };
    let _ = writeln!(s, "/setpagedevice where {{pop << /PageSize [{} {}]{request} >> setpagedevice}} if", ps::num(w), ps::num(h));
    s.push_str(&page_fonts);
    s.push_str("%%EndPageSetup\nVCdict begin\nq\n");
    if in_rip {
        s.push_str(&halftone(&colorants, inks, p.negative));
        if p.negative {
            // The clear ink of paper, black on every plate once the tones are inverted.
            let _ = writeln!(s, "{{1 exch sub}} settransfer [/Separation /All /DeviceCMYK {{dup dup dup}}] setcolorspace 0 setcolor");
            let _ = writeln!(s, "0 0 {} {} rectfill", ps::num(w), ps::num(h));
        }
    } else if p.negative {
        // Ink becomes clear and paper black: the inverted transfer paints the paper's white black.
        let _ = writeln!(s, "{{1 exch sub}} settransfer 1 g 0 0 {} {} rectfill", ps::num(w), ps::num(h));
    }
    if let Some((_, lpi, angle)) = p.ink {
        // A round dot.
        let _ = writeln!(s, "{} {} {SPOT_FUNCTION} setscreen", ps::num(lpi), ps::num(angle));
    }
    if let Some(f) = job.flatness {
        let _ = writeln!(s, "{} setflat", ps::num(f));
    }
    // Page space (y down) onto the paper (y up), then the drawing space.
    let _ = writeln!(s, "[1 0 0 -1 0 {}] cm", ps::num(h));
    let _ = writeln!(s, "{} cm", ps::matrix(p.view));
    if let Some(t) = p.window {
        ps::push_path(&mut s, &t.to_path(0.1), ps::PLACES);
        s.push_str("W\n");
    }
    for (i, m) in moves.iter().enumerate() {
        s.push_str("q\n");
        let _ = writeln!(s, "{} cm", ps::matrix(place_at(*m)));
        ps::push_path(&mut s, &r.to_path(0.1), ps::PLACES);
        s.push_str("W\n");
        // The setup defines the spot color spaces once; each copy draws the same body.
        if i == 0 {
            s.push_str(&art.setup);
        }
        s.push_str(&art.body);
        s.push_str("Q\n");
    }
    // The request names every ink of an in-RIP page; any other page has the inks of its art and marks.
    let mut art = art;
    art.shortened.extend(colorants.shortened_names(inks.iter().filter(|i| i.spot).map(|i| i.name.as_str())));
    let mut found = vec![art];
    if let Some(marks) = marks {
        // The marks' spot colour spaces are defined after the art is drawn: names may be reused.
        s.push_str(&marks.setup);
        for m in moves {
            let moved = *m != Vec2::ZERO;
            if moved {
                let _ = writeln!(s, "q\n{} cm", ps::matrix(Affine::translate(*m)));
            }
            s.push_str(&marks.body);
            if moved {
                s.push_str("Q\n");
            }
        }
        found.push(marks);
    }
    s.push_str("Q\nend\nshowpage\n%%PageTrailer\n");
    Ok((ps::fold_lines(s), found))
}

/// Write the sheets `pages` in `order` (indices into `pages`; copies repeat them) as one
/// PostScript file of `order.len()` pages. Each sheet is drawn once and repeated for its copies.
pub fn print(pages: &[PrintPage], order: &[usize], job: &PrintJob) -> Result<EpsOutput, String> {
    print_preparing(pages, order, job, |_| Ok(None))
}

/// [`print()`] with each document of `pages` replaced by the one `prepare` makes of it, as a plate is
/// by its flattened copy (`None`: it is drawn as it is). `prepare` takes the index of the first
/// sheet that prints the document. The sheets that share a document are drawn together, and the
/// prepared one is dropped before the next is made.
pub fn print_preparing(
    pages: &[PrintPage],
    order: &[usize],
    job: &PrintJob,
    prepare: impl FnMut(usize) -> Result<Option<Document>, String>,
) -> Result<EpsOutput, String> {
    use vectorcraft_effects::stroke::{STROKE_OUTLINE_LOBES, with_lobe_fallback};

    let _profiles = vectorcraft_render::keep_cmyk_profiles();
    let (out, fallback) = with_lobe_fallback(|| print_inner(pages, order, job, prepare));
    let mut out = out?;
    if fallback {
        out.warnings.push(STROKE_OUTLINE_LOBES.into());
    }
    Ok(out)
}

/// Write the PostScript print job and collect its warnings.
fn print_inner(
    pages: &[PrintPage],
    order: &[usize],
    job: &PrintJob,
    mut prepare: impl FnMut(usize) -> Result<Option<Document>, String>,
) -> Result<EpsOutput, String> {
    if order.is_empty() {
        return Err("nothing to print".into());
    }
    let mut drawn = vec![String::new(); pages.len()];
    let mut custom: Vec<(String, [f32; 4])> = vec![];
    let mut has_image_arrays = false;
    let (plates, mut warnings) = plate_colors(pages, order);
    let fonts = (job.fonts != PrintFonts::Outlines).then(|| RefCell::new(FontJob::new(job.fonts)));
    let mut used = UsedGlyphs::new();
    // The inks of all sheets, each once and in the order they are met, since the warnings list only
    // some of them.
    let mut shortened: Vec<(String, String)> = vec![];
    let mut listed = HashSet::new();
    // Only the sheets `order` prints are drawn: the fonts, warnings and colors of the others stay
    // out of the file.
    let mut printed = vec![false; pages.len()];
    for i in order {
        if let Some(p) = printed.get_mut(*i) {
            *p = true;
        }
    }
    // The printed sheets of each document, the documents in the order of their first sheets.
    let mut sharing: Vec<(&Document, Vec<usize>)> = vec![];
    for (i, (p, _)) in pages.iter().zip(printed).enumerate().filter(|(_, (_, printed))| *printed) {
        match sharing.iter_mut().find(|(doc, _)| std::ptr::eq(*doc, p.doc)) {
            Some((_, sheets)) => sheets.push(i),
            None => sharing.push((p.doc, vec![i])),
        }
    }
    for (doc, sheets) in sharing {
        let Some(first) = sheets.first() else { continue };
        vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
        let prepared = prepare(*first)?;
        let doc = prepared.as_ref().unwrap_or(doc);
        for i in sheets {
            let (Some(p), Some(slot)) = (pages.get(i), drawn.get_mut(i)) else { continue };
            vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
            let (s, found) = sheet(&PrintPage { doc, ..p.clone() }, job, &plates, fonts.as_ref())?;
            for (face, gids) in used_glyphs(&found) {
                used.entry(face).or_default().extend(gids);
            }
            for page in found {
                has_image_arrays |= page.has_image_arrays;
                shortened.extend(page.shortened.into_iter().filter(|ink| listed.insert(ink.clone())));
                for c in page.custom {
                    if !custom.iter().any(|(n, _)| *n == c.0) {
                        custom.push(c);
                    }
                }
                for w in page.warnings {
                    if !warnings.contains(&w) {
                        warnings.push(w);
                    }
                }
            }
            *slot = s;
            vectorcraft_doc::cancel::progress_step("Drawing PostScript sheets");
        }
    }
    warnings.extend(shortened_warnings(&shortened));
    vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
    // A Complete job defines every glyph of each face it shows once, before the first page.
    let (mut setup, mut setting_notes, mut resources) = (String::new(), vec![], vec![]);
    if let Some(f) = &fonts {
        let mut f = f.borrow_mut();
        let used = if f.mode == PrintFonts::Complete { f.every_glyph(&used) } else { used };
        if f.mode == PrintFonts::Complete {
            f.define(&used, &mut setup)?;
        }
        resources = f.resources(&used);
        for w in f.warnings.drain(..) {
            if !warnings.contains(&w) {
                warnings.push(w);
            }
        }
        setting_notes.append(&mut f.notes);
    }
    if job.data == DataFormat::Binary && has_image_arrays {
        setting_notes.push("Binary output sends Level 2 images placed more than once as ASCII85 text".into());
    }
    if job.level == Level::Two && job.device_inks.iter().any(|i| !i.print) {
        setting_notes.push("a PostScript Level 2 output device might separate the inks set not to print too".into());
    }
    let mut binary = false;
    let drawn: Vec<Vec<u8>> = drawn
        .into_iter()
        .map(|s| match job.data {
            DataFormat::Ascii => s.into_bytes(),
            DataFormat::Binary => {
                let (bytes, any) = to_binary(&s);
                binary |= any;
                bytes
            }
        })
        .collect();
    let (w, h) = pages.iter().fold((0.0f64, 0.0f64), |(w, h), p| (w.max(p.size.0), h.max(p.size.1)));
    let mut s = String::with_capacity(setup.len() + 4096);
    s.push_str("%!PS-Adobe-3.0\n"); // brand-ok: the DSC version line every conforming file starts with
    comments(&mut s, &job.title, job.created, job.level, &custom);
    if binary {
        s = s.replacen("%%DocumentData: Clean7Bit\n", "%%DocumentData: Binary\n", 1);
    }
    // The printer's fonts the job needs, or the fonts it sends.
    let key = if job.fonts == PrintFonts::Resident { "%%DocumentNeededResources: " } else { "%%DocumentSuppliedResources: " };
    for (i, name) in resources.iter().enumerate() {
        let _ = writeln!(s, "{}font {name}", if i == 0 { key } else { "%%+ " });
    }
    let _ = writeln!(s, "%%BoundingBox: 0 0 {} {}", w.ceil() as i64, h.ceil() as i64);
    let _ = writeln!(s, "%%Pages: {}\n%%PageOrder: Ascend\n%%EndComments", order.len());
    s.push_str("%%BeginProlog\n");
    s.push_str(ps::PROLOG);
    s.push_str("%%EndProlog\n%%BeginSetup\n");
    s.push_str(&setup);
    s.push_str("%%EndSetup\n");
    let size: usize = order.iter().filter_map(|i| drawn.get(*i)).map(Vec::len).sum();
    let mut out = Vec::with_capacity(size + s.len() + 64 * order.len());
    out.extend_from_slice(s.as_bytes());
    for (n, i) in order.iter().enumerate() {
        vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
        let page = drawn.get(*i).ok_or("a page out of range")?;
        out.extend_from_slice(format!("%%Page: {0} {0}\n", n + 1).as_bytes());
        out.extend_from_slice(page);
    }
    out.extend_from_slice(b"%%Trailer\n%%EOF\n");
    vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
    Ok(EpsOutput { bytes: out, warnings, setting_notes })
}

/// The glyphs `pages` showed through the job's fonts, together.
fn used_glyphs<'p>(pages: impl IntoIterator<Item = &'p Page>) -> UsedGlyphs {
    let mut used = UsedGlyphs::new();
    for page in pages {
        for (face, gids) in &page.fonts {
            used.entry(*face).or_default().extend(gids);
        }
    }
    used
}

#[cfg(test)]
mod tests;
