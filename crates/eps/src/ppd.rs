//! PostScript Printer Description (PPD) files: the page sizes a printer offers with their paper
//! dimensions and imageable areas, its PostScript language level and its default resolution
//! ([`parse_ppd`]).
//!
//! The syntax is the one <https://www.cups.org/doc/spec-ppd.html> describes: a `*PPD-Adobe:`
//! header, `*%` comment lines and `*Keyword Option/Translation: value` lines whose
//! value is a bare string or a quoted string that may run over several lines (`*End` after a
//! quoted value is skipped). Keywords this reader doesn't use are skipped. The printer's name and the
//! translations of page sizes are read in the encoding that `*LanguageEncoding` states.

use crate::ppd_names::{Encoding, file_text};

/// The largest PPD file accepted (bytes); callers bound their reads to this limit plus one.
pub const MAX_PPD_BYTES: usize = 4 << 20;
/// The most page sizes kept from one file.
const MAX_PAGE_SIZES: usize = 4096;
/// The paper sizes kept (pt): those a custom print paper can be.
const PAPER: std::ops::RangeInclusive<f64> = vectorcraft_pdf::MIN_PAPER_SIDE..=vectorcraft_pdf::MAX_PAPER_SIDE;

/// What a PPD file says about its printer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ppd {
    /// `*NickName`, else `*ModelName` (empty when it has neither).
    pub nickname: String,
    /// `*LanguageLevel`.
    pub language_level: Option<u32>,
    /// `*DefaultResolution` as dots per inch across and down (`600dpi`, `600x1200dpi`).
    pub default_resolution: Option<(u32, u32)>,
    /// `*DefaultPageSize`.
    pub default_page_size: Option<String>,
    /// The `*PageSize` options in the order the file lists them, with their sizes.
    pub page_sizes: Vec<PpdPageSize>,
}

/// One `*PageSize` option.
#[derive(Clone, Debug, PartialEq)]
pub struct PpdPageSize {
    /// The option keyword (`Letter`, `A4`).
    pub name: String,
    /// Its translation string with the hexadecimal codes in it read, else the keyword.
    pub label: String,
    /// `*PaperDimension` (pt), else the `/PageSize [w h]` of its code.
    pub width: f64,
    pub height: f64,
    /// `*ImageableArea`: `[left, bottom, right, top]` in pt from the paper's lower left corner.
    /// `None` when missing, malformed, inverted or outside the paper. Zero and subpoint areas
    /// are kept so print layout can refuse them rather than falling back to margins.
    pub imageable: Option<[f64; 4]>,
}

impl PpdPageSize {
    /// The widest edge the imageable area leaves unprinted on any side (pt); 0 without one.
    pub fn widest_margin(&self) -> f64 {
        self.imageable.map_or(0.0, |[l, b, r, t]| l.max(b).max(self.width - r).max(self.height - t).max(0.0))
    }
}

impl Ppd {
    /// The page size `name` (the keyword, else ignoring case).
    pub fn page_size(&self, name: &str) -> Option<&PpdPageSize> {
        let name = name.trim();
        self.page_sizes.iter().find(|p| p.name == name).or_else(|| self.page_sizes.iter().find(|p| p.name.eq_ignore_ascii_case(name)))
    }

    /// The page size `*DefaultPageSize` names, else the first one.
    pub fn default_size(&self) -> Option<&PpdPageSize> {
        self.default_page_size.as_deref().and_then(|n| self.page_size(n)).or(self.page_sizes.first())
    }
}

/// A main keyword line: keyword, option, translation and value.
struct Entry<'a> {
    keyword: &'a str,
    option: &'a str,
    translation: &'a str,
    value: String,
}

/// The PPD file `bytes` read → its page sizes, language level and default resolution; an error
/// when it is not a PPD file (no `*PPD-Adobe:` header), larger than [`MAX_PPD_BYTES`], or a
/// quoted value never ends.
pub fn parse_ppd(bytes: &[u8]) -> Result<Ppd, String> {
    if bytes.len() > MAX_PPD_BYTES {
        return Err(format!("the PPD file is larger than {} MB", MAX_PPD_BYTES >> 20));
    }
    let text = file_text(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let header = "*PPD-Adobe:"; // brand-ok: the header keyword every PPD file starts with
    if !text.trim_start().starts_with(header) {
        return Err("not a PPD file: it doesn't start with the PPD header".into());
    }
    let mut ppd = Ppd::default();
    // The names as written: the line that states their encoding can come after them.
    let (mut nickname, mut model) = (String::new(), String::new());
    let mut encoding = None;
    // Page sizes by keyword with their translations, in the order they first appear; dimensions and
    // areas come later.
    let mut sizes: Vec<(String, &str)> = vec![];
    let mut code_sizes = std::collections::HashMap::new();
    let mut dims = std::collections::HashMap::new();
    let mut areas = std::collections::HashMap::new();
    let mut seen = std::collections::HashSet::new();
    // A carriage return and the line feed after it end one line.
    let one_ending = |line| str::strip_suffix(line, '\n').map_or(line, |line| line.strip_suffix('\r').unwrap_or(line));
    let mut lines = text.split_inclusive('\n').flat_map(|line| one_ending(line).split('\r')).enumerate();
    while let Some((n, line)) = lines.next() {
        let Some(head) = line.strip_prefix('*') else { continue };
        if head.starts_with('%') || head.trim() == "End" {
            continue;
        }
        let Some(mut e) = entry(head) else { continue };
        // A quoted value runs to its closing quote, over line ends.
        if let Some(rest) = e.value.strip_prefix('"') {
            let mut value = String::new();
            let mut tail = rest;
            loop {
                if let Some(end) = tail.find('"') {
                    value.push_str(&tail[..end]);
                    break;
                }
                value.push_str(tail);
                value.push('\n');
                if value.len() > MAX_PPD_BYTES {
                    return Err(format!("line {}: a quoted value never ends", n + 1));
                }
                match lines.next() {
                    Some((_, next)) => tail = next,
                    None => return Err(format!("line {}: a quoted value never ends", n + 1)),
                }
            }
            e.value = value;
        }
        let value = e.value.trim();
        match e.keyword {
            "LanguageEncoding" if encoding.is_none() && !value.is_empty() => encoding = Some(Encoding::of(value)),
            "NickName" => nickname = e.value,
            "ModelName" => model = e.value,
            "LanguageLevel" => ppd.language_level = value.parse().ok().filter(|l| (1..=99).contains(l)),
            "DefaultResolution" => ppd.default_resolution = resolution(value),
            "DefaultPageSize" if !value.is_empty() => ppd.default_page_size = Some(value.to_string()),
            "PageSize" if !e.option.is_empty() && e.option != "Custom" => {
                if sizes.len() < MAX_PAGE_SIZES && seen.insert(e.option.to_string()) {
                    sizes.push((e.option.to_string(), e.translation));
                }
                if let Some(s) = code_size(value) {
                    code_sizes.insert(e.option.to_string(), s);
                }
            }
            "PaperDimension" if !e.option.is_empty() => {
                if let [w, h] = numbers(value)[..] {
                    dims.insert(e.option.to_string(), (w, h));
                }
            }
            "ImageableArea" if !e.option.is_empty() => {
                if let [l, b, r, t] = numbers(value)[..] {
                    areas.insert(e.option.to_string(), [l, b, r, t]);
                }
            }
            _ => {}
        }
    }
    let encoding = encoding.unwrap_or_default();
    ppd.nickname = encoding.name(&nickname);
    if ppd.nickname.is_empty() {
        ppd.nickname = encoding.name(&model);
    }
    for (name, translation) in sizes {
        let Some((width, height)) = dims.get(&name).or_else(|| code_sizes.get(&name)).copied() else { continue };
        if !(PAPER.contains(&width) && PAPER.contains(&height)) {
            continue;
        }
        let imageable = areas.get(&name).copied().filter(|&[l, b, r, t]| {
            [l, b, r, t].iter().all(|v| v.is_finite()) && l >= 0.0 && b >= 0.0 && r <= width && t <= height && r >= l && t >= b
        });
        let label = encoding.label(&name, translation);
        ppd.page_sizes.push(PpdPageSize { name, label, width, height, imageable });
    }
    Ok(ppd)
}

/// The keyword, option, translation and (raw) value of a main keyword line, `*` taken off.
fn entry(head: &str) -> Option<Entry<'_>> {
    let key_end = head.find(|c: char| c == ':' || c.is_ascii_whitespace())?;
    let keyword = &head[..key_end];
    if keyword.is_empty() {
        return None;
    }
    let rest = &head[key_end..];
    let (option, translation, value) = if let Some(v) = rest.strip_prefix(':') {
        ("", "", v)
    } else {
        let rest = rest.trim_start();
        let opt_end = rest.find(['/', ':'])?;
        let option = rest[..opt_end].trim();
        let after = &rest[opt_end..];
        match after.strip_prefix('/') {
            Some(t) => {
                let colon = t.find(':')?;
                (option, &t[..colon], &t[colon + 1..])
            }
            None => (option, "", after.strip_prefix(':')?),
        }
    };
    Some(Entry { keyword, option, translation, value: value.trim_start().to_string() })
}

/// The finite numbers in `s`, at most eight.
fn numbers(s: &str) -> Vec<f64> {
    s.split(|c: char| c.is_ascii_whitespace() || c == '[' || c == ']')
        .filter(|t| !t.is_empty())
        .take(8)
        .map_while(|t| t.parse::<f64>().ok().filter(|v| v.is_finite()))
        .collect()
}

/// The `[w h]` after `/PageSize` in a page size's PostScript code.
fn code_size(code: &str) -> Option<(f64, f64)> {
    let at = code.find("/PageSize")? + "/PageSize".len();
    let rest = code.get(at..)?.trim_start().strip_prefix('[')?;
    let end = rest.find(']')?;
    match numbers(&rest[..end])[..] {
        [w, h] => Some((w, h)),
        _ => None,
    }
}

/// `600dpi` → (600, 600); `600x1200dpi` → (600, 1200).
fn resolution(s: &str) -> Option<(u32, u32)> {
    let digits = s.trim().strip_suffix("dpi")?;
    let (x, y) = digits.split_once('x').unwrap_or((digits, digits));
    let (x, y) = (x.trim().parse::<u32>().ok()?, y.trim().parse::<u32>().ok()?);
    (x > 0 && y > 0).then_some((x, y))
}

#[cfg(test)]
mod tests {
    use super::{MAX_PPD_BYTES, parse_ppd};

    const SAMPLE: &str = "*PPD-Adobe: \"4.3\"\r\n*% A comment: *PageSize Fake/Fake: \"\"\r\n*ModelName: \"Model\"\r\n*NickName: \"Test Printer v1\"\r\n*LanguageLevel: \"2\"\r\n*DefaultResolution: 600x1200dpi\r\n*OpenUI *PageSize/Media Size: PickOne\r\n*DefaultPageSize: A4\r\n*PageSize Letter/US Letter: \"<</PageSize[612 792]/ImageableArea[18 36 594 756]>>setpagedevice\"\r\n*End\r\n*PageSize A4/A4 210 x 297 mm: \"<</PageSize[595 842]>>\r\nsetpagedevice\"\r\n*End\r\n*PageSize Tiny: \"<</PageSize[2 2]>>setpagedevice\"\r\n*PageSize Label/25 mm Label: \"<</PageSize[70 70]>>setpagedevice\"\r\n*PageSize Custom/Custom: \"\"\r\n*PageSize Card/Card: \"<</PageSize [288 432]>>setpagedevice\"\r\n*CloseUI: *PageSize\r\n*ImageableArea Letter/US Letter: \"18 36 594 756\"\r\n*ImageableArea A4: \"12 12 700 830\"\r\n*PaperDimension Letter/US Letter: \"612 792\"\r\n*PaperDimension A4/A4: \"595 842\"\r\n";

    #[test]
    fn a_ppd_gives_its_page_sizes_level_and_resolution() {
        let ppd = parse_ppd(SAMPLE.as_bytes()).unwrap();
        assert_eq!(ppd.nickname, "Test Printer v1");
        assert_eq!(ppd.language_level, Some(2));
        assert_eq!(ppd.default_resolution, Some((600, 1200)));
        let names: Vec<&str> = ppd.page_sizes.iter().map(|p| p.name.as_str()).collect();
        // Tiny is smaller than a print paper can be, Custom has no size and the comment is no option.
        // Label stock under an inch is kept.
        assert_eq!(names, ["Letter", "A4", "Label", "Card"]);
        let label = ppd.page_size("Label").unwrap();
        assert_eq!((label.label.as_str(), label.width, label.height), ("25 mm Label", 70.0, 70.0));
        let letter = ppd.page_size("letter").unwrap();
        assert_eq!((letter.label.as_str(), letter.width, letter.height), ("US Letter", 612.0, 792.0));
        assert_eq!(letter.imageable, Some([18.0, 36.0, 594.0, 756.0]));
        assert_eq!(letter.widest_margin(), 36.0);
        // A4's imageable area reaches past the paper's right edge: left out.
        let a4 = ppd.default_size().unwrap();
        assert_eq!((a4.name.as_str(), a4.label.as_str(), a4.imageable), ("A4", "A4 210 x 297 mm", None));
        assert_eq!(a4.widest_margin(), 0.0);
        // No PaperDimension: the size comes from the page size's code.
        let card = ppd.page_size("Card").unwrap();
        assert_eq!((card.width, card.height, card.label.as_str()), (288.0, 432.0, "Card"));
    }

    #[test]
    fn the_model_name_stands_in_for_a_missing_nickname_and_the_first_size_for_the_default() {
        let ppd = parse_ppd(b"*PPD-Adobe: \"4.3\"\n*ModelName: \"Plain\"\n*PageSize B/B: \"<</PageSize[200 300]>>setpagedevice\"\n").unwrap();
        assert_eq!(ppd.nickname, "Plain");
        assert_eq!(ppd.default_size().map(|p| p.name.as_str()), Some("B"));
        assert_eq!((ppd.language_level, ppd.default_resolution), (None, None));
    }

    #[test]
    fn ppd_text_preserves_utf8_and_latin1_labels() {
        for (bytes, expected) in [
            (b"*PPD-Adobe: \"4.3\"\n*NickName: \"Caf\xe9\"\n*PageSize A/Caf\xe9: \"/PageSize[200 300]\"\n".as_slice(), "Café"),
            ("*PPD-Adobe: \"4.3\"\n*NickName: \"日本語\"\n*PageSize A/日本語: \"/PageSize[200 300]\"\n".as_bytes(), "日本語"),
        ] {
            let ppd = parse_ppd(bytes).unwrap();
            assert_eq!(ppd.nickname, expected);
            assert_eq!(ppd.page_sizes[0].label, expected);
        }
    }

    /// A PPD file with the line `encoding`, whose printer and one page size (`Size`) have the name
    /// `written`.
    fn named(encoding: &str, written: &[u8]) -> Vec<u8> {
        let head = format!("*PPD-Adobe: \"4.3\"\n{encoding}\n*NickName: \"");
        [head.as_bytes(), written, b"\"\n*PageSize Size/", written, b": \"/PageSize[200 300]\"\n"].concat()
    }

    #[test]
    fn ppd_names_are_read_in_the_encoding_the_file_states() {
        let (none, latin, windows) = ("", "*LanguageEncoding: ISOLatin1", "*LanguageEncoding: WindowsANSI");
        let (utf8, other) = ("*LanguageEncoding: UTF-8", "*LanguageEncoding: ISOLatin2");
        let rows: [(&str, &[u8], &str); _] = [
            (none, b"ausw<E4>hlen", "auswählen"),
            (latin, b"<41 34> gro<DF>", "A4 groß"),
            // ISO 8859-1 has no letter at 96, coded or not.
            (latin, b"A4 <96> Foto", "A4 <96> Foto"),
            (latin, b"A4 \x96 Foto", "A4 Foto"),
            (windows, b"A4 <96> <84>Foto<93>", "A4 \u{2013} \u{201e}Foto\u{201c}"),
            (windows, b"A4 \x96 gro\xdf", "A4 \u{2013} groß"),
            (windows, b"Foto\x85", "Foto\u{2026}"),
            ("*LanguageEncoding : windowsansi ", b"<80>", "\u{20ac}"),
            // Windows code page 1252 has no letter at 81.
            (windows, b"<4181>", "<4181>"),
            (utf8, b"ausw<C3A4>hlen", "auswählen"),
            ("*LanguageEncoding: utf8", b"<E3><83><AC>", "\u{30ec}"),
            // A letter that is cut off, and a byte that starts none.
            (utf8, b"<C3>x", "<C3>x"),
            (utf8, b"<E4>x", "<E4>x"),
            (other, b"<41>b<E4>", "Ab<E4>"),
            // 83 4A is one letter in Shift JIS: 4A after another code is no ASCII letter.
            ("*LanguageEncoding: JIS83-RKSJ", b"<41><83><4A>", "A<83><4A>"),
            ("*LanguageEncoding: JIS83-RKSJ", b"<41>\xb6<4A>", "A\u{b6}<4A>"),
            // No pairs of digits, no end, and a part after a loose bracket.
            (none, b"<> <4> <4G> <E4", "<> <4> <4G> <E4"),
            (none, b"a<b<41>", "a<bA"),
            (none, b"A4<0D0A>Foto", "A4 Foto"),
            (utf8, b"A4<E280A8>Foto", "A4 Foto"),
        ];
        for (encoding, written, expected) in rows {
            let ppd = parse_ppd(&named(encoding, written)).unwrap();
            let shown = String::from_utf8_lossy(written);
            assert_eq!(ppd.nickname, expected, "printer, {encoding}, {shown}");
            assert_eq!(ppd.page_sizes[0].label, expected, "page size, {encoding}, {shown}");
        }
    }

    #[test]
    fn ppd_encoding_counts_wherever_its_line_stands_and_however_lines_end() {
        for end in ["\n", "\r\n", "\r"] {
            let lines =
                ["*PPD-Adobe: \"4.3\"", "*PageSize A/<96>: \"/PageSize[200 300]\"", "*LanguageEncodings: x", "*LanguageEncoding: WindowsANSI", ""];
            let ppd = parse_ppd(lines.join(end).as_bytes()).unwrap();
            assert_eq!(ppd.page_sizes[0].label, "\u{2013}", "{end:?}");
        }
        // A line inside a quoted value, and a blank value, state nothing.
        let quoted = b"*PPD-Adobe: \"4.3\"\n*JCLOpen: \"\n*LanguageEncoding: WindowsANSI\n\"\n*End\n*LanguageEncoding:\n\
            *LanguageEncoding: UTF-8\n*PageSize A/<C3A4>: \"/PageSize[200 300]\"\n";
        assert_eq!(parse_ppd(quoted).unwrap().page_sizes[0].label, "ä");
    }

    #[test]
    fn ppd_page_size_keywords_stay_as_written() {
        let text = "*PPD-Adobe: \"4.3\"\n*DefaultPageSize: B<35>\n*PageSize A4/<20>: \"\"\n*PageSize B<35>: \"\"\n*PageSize C<35>/C<35>: \"\"\n\
            *PageSize D<35>/D<35> quer: \"\"\n*PaperDimension A4: \"595 842\"\n*PaperDimension B<35>: \"499 709\"\n\
            *PaperDimension C<35>: \"459 649\"\n*PaperDimension D<35>: \"649 459\"\n";
        let ppd = parse_ppd(text.as_bytes()).unwrap();
        let sizes: Vec<_> = ppd.page_sizes.iter().map(|p| (p.name.as_str(), p.label.as_str(), p.width)).collect();
        // Without a translation, or with a blank one, the keyword is the label.
        assert_eq!(sizes, [("A4", "A4", 595.0), ("B<35>", "B<35>", 499.0), ("C<35>", "C5", 459.0), ("D<35>", "D5 quer", 649.0)]);
        assert_eq!(ppd.default_size().map(|p| p.width), Some(499.0));
        // The stated encoding changes the label of a keyword, and the keyword stays the same.
        let ppd = parse_ppd(b"*PPD-Adobe: \"4.3\"\n*LanguageEncoding: WindowsANSI\n*PageSize A\x96B: \"/PageSize[200 300]\"\n").unwrap();
        assert_eq!((ppd.page_sizes[0].name.as_str(), ppd.page_sizes[0].label.as_str()), ("A\u{96}B", "A\u{2013}B"));
    }

    #[test]
    fn ppd_names_keep_255_letters_however_they_are_written() {
        // Four bytes in four parts are the longest way to write one letter.
        for count in [254, 255, 256] {
            let written = "<F0><9F><98><80>".repeat(count);
            let ppd = parse_ppd(&named("*LanguageEncoding: UTF-8", written.as_bytes())).unwrap();
            assert_eq!(ppd.page_sizes[0].label, "\u{1f600}".repeat(count.min(255)), "{count}");
        }
    }

    #[test]
    fn ppd_imageable_area_must_stay_inside_each_paper_edge() {
        for area in [
            "10 10 612 792",
            "10 10 612.4 780",
            "10 10 600 792.4",
            "-0.1 10 600 780",
            "10 -0.1 600 780",
            "10 10 9 780",
            "10 10 600 9",
            "NaN 10 600 780",
            "10 10 inf 780",
        ] {
            let text = format!("*PPD-Adobe: \"4.3\"\n*PageSize A: \"/PageSize[612 792]\"\n*ImageableArea A: \"{area}\"\n");
            let ppd = parse_ppd(text.as_bytes()).unwrap();
            assert_eq!(ppd.page_sizes[0].imageable.is_some(), area == "10 10 612 792", "{area}");
        }
    }

    #[test]
    fn ppd_keeps_zero_and_subpoint_imageable_areas() {
        for area in ["35 0 35 70", "0 35 70 35", "35 35 35 35", "35 0 35.5 70", "0 35 70 35.5"] {
            let text = format!("*PPD-Adobe: \"4.3\"\n*PageSize Label: \"/PageSize[70 70]\"\n*ImageableArea Label: \"{area}\"\n");
            let ppd = parse_ppd(text.as_bytes()).unwrap();
            let expected: Vec<f64> = area.split_whitespace().map(|n| n.parse().unwrap()).collect();
            assert_eq!(ppd.page_sizes[0].imageable.unwrap().as_slice(), expected, "{area}");
        }
    }

    #[test]
    fn ppd_duplicate_metadata_keeps_last_values_and_first_size_order() {
        let text = b"*PPD-Adobe: \"4.3\"\n*PageSize B/First: \"/PageSize[200 300]\"\n*PageSize A: \"/PageSize[350 450]\"\n*PageSize A/Last code: \"/PageSize[400 500]\"\n*PageSize B/Second: \"/PageSize[300 400]\"\n*PaperDimension B: \"500 600\"\n*PaperDimension B: \"600 700\"\n*ImageableArea B: \"10 20 300 400\"\n*ImageableArea B: \"20 30 500 600\"\n*PaperDimension A: \"bad\"\n*ImageableArea A: \"1 2 300 400\"\n*ImageableArea A: \"1 2 401 500\"\n*ImageableArea Missing: \"0 0 200 300\"\n";
        let ppd = parse_ppd(text).unwrap();
        assert_eq!(ppd.page_sizes.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["B", "A"]);
        let b = &ppd.page_sizes[0];
        assert_eq!((b.label.as_str(), b.width, b.height, b.imageable), ("First", 600.0, 700.0, Some([20.0, 30.0, 500.0, 600.0])));
        let a = &ppd.page_sizes[1];
        assert_eq!((a.width, a.height, a.label.as_str(), a.imageable), (400.0, 500.0, "A", None));
    }

    #[test]
    fn files_that_are_no_ppd_are_refused() {
        assert!(parse_ppd(b"").unwrap_err().contains("not a PPD file"));
        assert!(parse_ppd(b"%!PS-Adobe-3.0\n").unwrap_err().contains("not a PPD file"));
        let open = parse_ppd(b"*PPD-Adobe: \"4.3\"\n*NickName: \"never ends\n").unwrap_err();
        assert!(open.contains("line 2") && open.contains("never ends"), "{open}");
        // The line is the same however the file ends its lines.
        for end in ["\r\n", "\r"] {
            let text = ["*PPD-Adobe: \"4.3\"", "*% A comment", "*NickName: \"never ends", "more"].join(end);
            assert_eq!(parse_ppd(text.as_bytes()).unwrap_err(), "line 3: a quoted value never ends", "{end:?}");
        }
        let big = vec![b' '; MAX_PPD_BYTES + 1];
        assert!(parse_ppd(&big).unwrap_err().contains("larger than"));
    }
}
