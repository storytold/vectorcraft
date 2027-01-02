//! The text of an SVG or SVGZ file from the shared source ([`Source`]): read from disk in order, and
//! unpacked as it is read, so a compressed file on disk is never held in memory.

use std::borrow::Cow;
use std::io::{self, BufRead, Read};

use craft_svg::svgz;
use encoding_rs::{CoderResult, Encoding};
use flate2::bufread::GzDecoder;
use vectorcraft_doc::cancel;
use vectorcraft_doc::source::{Chunks, SPARE_MEMORY, Source, SourceError, SourceReader, free_memory};

use crate::chunks::{PACKED, Past, Room};
use crate::{MAX_SVGZ, SvgError, is_svgz, not_utf8};

/// Compressed bytes held at a time.
const PART: usize = 64 << 10;

/// Most bytes unpacked at a time.
const STEP: usize = 4 << 20;

/// Whether to go on unpacking.
type Check = fn() -> Result<(), SourceError>;

/// Why [`read_text`] gives no text.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The file can't be read any further.
    #[error(transparent)]
    Source(#[from] SourceError),
    /// Its bytes are not SVG text.
    #[error(transparent)]
    Svg(#[from] SvgError),
}

/// The end of the warning about bytes that are not characters of the encoding the file names.
pub(crate) const REPLACED_BYTES: &str = "has bytes that are not characters of it: each was read as U+FFFD";

/// The text of an SVG file.
#[derive(Debug)]
pub struct SvgText<'a> {
    pub text: Cow<'a, str>,
    /// What the file holds that is not in the text.
    pub warning: Option<String>,
}

impl<'a> From<Cow<'a, str>> for SvgText<'a> {
    fn from(text: Cow<'a, str>) -> Self {
        Self { text, warning: None }
    }
}

/// The text of the SVG or SVGZ `file`, as [`crate::text_of`] gives it. A file in memory that is UTF-8
/// and not compressed lends its text.
///
/// An SVGZ file may unpack to `MAX_SVGZ` (512 MiB) for each 4 MiB of compressed input. In the web app
/// the total limit is `MAX_SVGZ`. Bytes beyond the first `MAX_SVGZ` require free memory
/// ([`SvgError::NoMemory`] from [`crate::text_of`], [`SourceError::Memory`] here).
///
/// This does not call [`Source::finish`]. The caller does that, even after an error, to find out if
/// the file on disk changed.
pub fn read_text(file: Source<'_>) -> Result<SvgText<'_>, ReadError> {
    text_up_to(file, room_of(file.len()))
}

/// The room for what an SVGZ file of `len` bytes unpacks to: [`MAX_SVGZ`] for each chunk of it.
pub(crate) fn room_of(len: u64) -> Room {
    Room::of(Chunks::of(len, PACKED), MAX_SVGZ)
}

/// [`read_text`], an SVGZ file unpacking within `room`.
fn text_up_to(file: Source<'_>, room: Room) -> Result<SvgText<'_>, ReadError> {
    if is_svgz(file.head()) {
        return Ok(owned_text(unpacked(file, room, || cancel::check().map_err(SourceError::from))?)?);
    }
    match file {
        Source::File(_) => {
            let bytes = file.read_at(0, file.len())?.ok_or(SourceError::Changed)?;
            Ok(owned_text(bytes)?)
        }
        memory => Ok(decoded(memory.head())?),
    }
}

/// The error of an SVGZ file that unpacks to more than `most` bytes.
fn too_big(most: usize) -> SvgError {
    SvgError::TooBig(format!("the SVGZ file unpacks to more than {} MB", most >> 20))
}

/// The text of the plain bytes of an SVG file. UTF-8 text stays in their buffer.
pub(crate) fn owned_text(mut bytes: Vec<u8>) -> Result<SvgText<'static>, SvgError> {
    let len = match decoded(&bytes)? {
        SvgText { text: Cow::Owned(text), warning } => return Ok(SvgText { text: Cow::Owned(text), warning }),
        SvgText { text: Cow::Borrowed(text), .. } => text.len(),
    };
    // What comes before the text is the byte order mark.
    bytes.drain(..bytes.len() - len);
    String::from_utf8(bytes).map(|text| SvgText::from(Cow::Owned(text))).map_err(|_| not_utf8())
}

/// The text of `bytes`, which aren't compressed, lent where it is UTF-8. Text longer than [`MAX_SVGZ`] is
/// converted from another encoding only where there is the memory for it.
pub(crate) fn decoded(bytes: &[u8]) -> Result<SvgText<'_>, SvgError> {
    if bytes.len() as u64 > MAX_SVGZ && is_converted(bytes) {
        room_to_decode(bytes.len() as u64)?;
    }
    match named(bytes) {
        Named::Shared => svgz::decode(bytes).map(SvgText::from).map_err(|_| not_utf8()),
        Named::Latin1 => Ok(encoding_rs::mem::decode_latin1(bytes).into()),
        Named::Other(encoding) => converted(bytes, encoding),
        Named::Unknown(name) => std::str::from_utf8(bytes)
            .map(|text| Cow::Borrowed(text).into())
            .map_err(|_| SvgError::Parse(format!("the SVG names the encoding {name:?}, which VectorCraft doesn't read"))),
    }
}

/// The encoding that the XML declaration of an SVG file names.
enum Named {
    /// One that [`svgz::decode`] reads, or none.
    Shared,
    /// ISO 8859-1, by any of its names.
    Latin1,
    /// An encoding of the Encoding Standard, <https://encoding.spec.whatwg.org/#names-and-labels>.
    Other(&'static Encoding),
    /// None that is read, with the name as the file writes it.
    Unknown(String),
}

/// The names of ASCII, which is read as UTF-8. The Encoding Standard gives windows-1252 for them.
const ASCII_NAMES: [&str; 3] = ["ascii", "us-ascii", "ansi_x3.4-1968"];

/// The names of ISO 8859-1. The Encoding Standard gives windows-1252 for most of them, which has other characters
/// at 0x80 to 0x9F.
const LATIN1_NAMES: [&str; 12] = [
    "iso-8859-1",
    "iso8859-1",
    "iso_8859-1",
    "latin1",
    "latin-1",
    "l1",
    "cp819",
    "csisolatin1",
    "ibm819",
    "iso-ir-100",
    "iso88591",
    "iso_8859-1:1987",
];

fn named(bytes: &[u8]) -> Named {
    let Some(name) = declared(bytes) else { return Named::Shared };
    let is_one_of = |names: &[&str]| names.iter().any(|known| name.eq_ignore_ascii_case(known));
    if is_one_of(&ASCII_NAMES) {
        return Named::Shared;
    }
    if is_one_of(&LATIN1_NAMES) {
        return Named::Latin1;
    }
    match Encoding::for_label_no_replacement(name.as_bytes()) {
        // Text in UTF-16 starts with a byte order mark. Without one, the bytes that name it are not UTF-16.
        Some(encoding) if [encoding_rs::UTF_8, encoding_rs::UTF_16LE, encoding_rs::UTF_16BE].contains(&encoding) => Named::Shared,
        Some(encoding) => Named::Other(encoding),
        None => Named::Unknown(name),
    }
}

/// The longest XML declaration that is read for the name of an encoding.
const MAX_DECLARATION: usize = 1 << 16;

/// The encoding name in the XML declaration, as the file writes it.
fn declared(bytes: &[u8]) -> Option<String> {
    let start = bytes.get(..MAX_DECLARATION).unwrap_or(bytes);
    // Other instructions, such as `<?xml-stylesheet`, name no encoding of the file.
    if !start.strip_prefix(b"<?xml").and_then(<[u8]>::first).is_some_and(u8::is_ascii_whitespace) {
        return None;
    }
    let declaration = String::from_utf8_lossy(start.split(|b| *b == b'>').next()?);
    let at = declaration.to_ascii_lowercase().find("encoding")?;
    let value = declaration.get(at + "encoding".len()..)?.trim_start().strip_prefix('=')?.trim_start();
    let value = value.strip_prefix(['"', '\'']).unwrap_or(value);
    let name = value.split(|c: char| matches!(c, '"' | '\'' | '?') || c.is_whitespace()).next()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// Are `bytes` in `encoding` the same text in UTF-8?
fn is_utf8_too(bytes: &[u8], encoding: &'static Encoding) -> bool {
    encoding.is_ascii_compatible() && bytes.is_ascii()
}

/// The text of `bytes`, which are in `encoding`. A byte that is no character of it becomes U+FFFD, with a warning.
fn converted<'a>(bytes: &'a [u8], encoding: &'static Encoding) -> Result<SvgText<'a>, SvgError> {
    if is_utf8_too(bytes, encoding) {
        return std::str::from_utf8(bytes).map(|text| Cow::Borrowed(text).into()).map_err(|_| not_utf8());
    }
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let most = decoder.max_utf8_buffer_length(bytes.len()).ok_or(SvgError::NoMemory)?;
    let mut text = String::new();
    text.try_reserve_exact(most).map_err(|_| SvgError::NoMemory)?;
    let (result, _, is_replaced) = decoder.decode_to_string(bytes, &mut text, true);
    if result != CoderResult::InputEmpty {
        return Err(SvgError::NoMemory);
    }
    text.shrink_to_fit();
    let warning = is_replaced.then(|| format!("SVG text in the encoding {} {REPLACED_BYTES}", encoding.name()));
    Ok(SvgText { text: Cow::Owned(text), warning })
}

/// Does [`decoded`] write the text of `bytes` anew? It converts what isn't UTF-8, and all of a file whose
/// XML declaration names ISO 8859-1.
fn is_converted(bytes: &[u8]) -> bool {
    match named(bytes) {
        Named::Shared => {
            let start = bytes.get(..200).unwrap_or(bytes);
            matches!(svgz::decode(start), Ok(Cow::Owned(_))) || std::str::from_utf8(bytes).is_err()
        }
        Named::Latin1 => true,
        Named::Other(encoding) => !is_utf8_too(bytes, encoding),
        Named::Unknown(_) => false,
    }
}

/// How many times the bytes that aren't UTF-8 their text takes while it is made. ISO 8859-1 and UTF-16 text may be
/// twice as long, and it grows from a buffer as long as the bytes. Text in another encoding is made in a buffer for
/// three bytes from each byte.
const DECODED_COPIES: u64 = 3;

/// Fails when `len` bytes that aren't UTF-8 don't leave the memory for their text. Where the free memory isn't
/// known, they are decoded.
fn room_to_decode(len: u64) -> Result<(), SvgError> {
    let needed = len.saturating_mul(DECODED_COPIES).saturating_add(SPARE_MEMORY);
    if free_memory().is_some_and(|free| free < needed) { Err(SvgError::NoMemory) } else { Ok(()) }
}

/// What the SVGZ `file` unpacks to, within `room`. It takes the files that [`svgz::inflate`]
/// takes: gzip members one after another are one file, and bytes after the last one are left out.
pub(crate) fn unpacked(file: Source<'_>, room: Room, check: Check) -> Result<Vec<u8>, ReadError> {
    let mut rest = Packed { reader: file.reader(0), held: Vec::new(), at: 0 };
    let mut out = Vec::new();
    let mut first = true;
    while rest.starts_member().map_err(SourceError::from)? {
        let kept = out.len();
        let mut member = GzDecoder::new(rest);
        // A valid header identifies a member even if its body or trailer is damaged.
        let recognized = member.header().is_some();
        let read = unpack_member(&mut member, &mut out, room, check);
        rest = member.into_inner();
        match read {
            // Bytes after the last member that only start like one.
            Err(ReadError::Svg(SvgError::Parse(_))) if !first && !recognized => {
                out.truncate(kept);
                break;
            }
            read => read?,
        }
        first = false;
    }
    if is_svgz(&out) {
        return Err(SvgError::Parse(svgz::Error::Nested(out.len()).to_string()).into());
    }
    // The text is held while the document is made.
    out.shrink_to_fit();
    Ok(out)
}

/// Adds what `member` unpacks to to `out`, which stays within `room`, with a call of `check` before each
/// [`STEP`].
fn unpack_member(member: &mut GzDecoder<Packed<'_>>, out: &mut Vec<u8>, room: Room, check: Check) -> Result<(), ReadError> {
    let most = usize::try_from(room.most()).unwrap_or(usize::MAX);
    let mut part = Vec::new();
    loop {
        check()?;
        // One byte more than there is room for tells a file that is too large.
        let step = most.saturating_sub(out.len()).saturating_add(1).min(STEP);
        part.clear();
        let read = member.by_ref().take(step as u64).read_to_end(&mut part);
        match room.add(out, &part) {
            Err(Past::Limit) => return Err(too_big(most).into()),
            Err(Past::Memory) => return Err(SourceError::Memory.into()),
            Ok(()) => {}
        }
        if read.map_err(unpack_error)? == 0 {
            return Ok(());
        }
    }
}

/// The error of a member: that of the source under it, or of its data.
fn unpack_error(e: io::Error) -> ReadError {
    match e.downcast::<SourceError>() {
        Ok(e) => e.into(),
        Err(e) if e.kind() == io::ErrorKind::OutOfMemory => SourceError::Memory.into(),
        Err(e) => SvgError::Parse(format!("not a valid SVGZ file: {e}")).into(),
    }
}

/// The compressed bytes of a file, in parts.
struct Packed<'a> {
    reader: SourceReader<'a>,
    held: Vec<u8>,
    /// The bytes of `held` already taken.
    at: usize,
}

impl Packed<'_> {
    /// The bytes held and not yet taken.
    fn left(&self) -> &[u8] {
        self.held.get(self.at..).unwrap_or_default()
    }

    /// Reads on until at least `least` bytes are held, or the file ends.
    fn hold(&mut self, least: usize) -> io::Result<()> {
        while self.left().len() < least {
            self.held.drain(..self.at);
            self.at = 0;
            let have = self.held.len();
            self.held.resize(PART.max(least), 0);
            let read = self.reader.read(self.held.get_mut(have..).unwrap_or_default());
            self.held.truncate(have + read.as_ref().map_or(0, |n| *n));
            if read? == 0 {
                break;
            }
        }
        Ok(())
    }

    /// Whether a gzip member may start here.
    fn starts_member(&mut self) -> io::Result<bool> {
        self.hold(2)?;
        Ok(is_svgz(self.left()))
    }
}

impl Read for Packed<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.fill_buf()?.read(out)?;
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for Packed<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.hold(1)?;
        Ok(self.left())
    }

    fn consume(&mut self, n: usize) {
        self.at = self.at.saturating_add(n).min(self.held.len());
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;

    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::source::{OpenFile, with_free};
    use vectorcraft_testkit::TempDir;

    use super::*;
    use crate::{compress_bytes, text_of};

    const SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\"><title>caf\u{e9} \u{1f600}</title></svg>";

    /// Reads `bytes` as `read` does from a file on disk → its result, and whether the file was held whole.
    fn on_disk<T>(bytes: &[u8], read: impl FnOnce(Source<'_>) -> T) -> (T, bool) {
        let dir = TempDir::new("svg-read");
        let path = dir.join("art");
        std::fs::write(&path, bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let read = read(Source::File(&file));
        (read, file.is_held_whole())
    }

    /// Text of `len` bytes or more that hardly compresses.
    fn noise(len: usize) -> String {
        let mut state = 1u64;
        let mut out = String::from("<svg>");
        while out.len() < len {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            out.push_str(&format!("{:x}", state >> 16));
        }
        out + "</svg>"
    }

    /// The bytes that `text_of` takes and those it doesn't give the same from disk and from memory.
    #[test]
    fn a_file_gives_the_text_that_its_bytes_give() {
        let utf16: Vec<u8> = [0xff, 0xfe].into_iter().chain(SVG.encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let marked = [&b"\xef\xbb\xbf"[..], SVG.as_bytes()].concat();
        let (a, b) = SVG.split_at(20);
        let two = [compress_bytes(a.as_bytes()), compress_bytes(b.as_bytes())].concat();
        let packed = compress_bytes(SVG.as_bytes());
        let mut wrong_sum = two.clone();
        let sum = wrong_sum.len() - 8;
        wrong_sum[sum] ^= 1;
        let large = noise(3 * PART);
        let files: [(&str, Vec<u8>, Option<&str>); _] = [
            ("UTF-8", SVG.into(), Some(SVG)),
            ("a byte order mark", marked.clone(), Some(SVG)),
            ("UTF-16", utf16.clone(), Some(SVG)),
            (
                "ISO 8859-1",
                b"<?xml version='1.0' encoding='latin1'?><svg>\xe9</svg>".into(),
                Some("<?xml version='1.0' encoding='latin1'?><svg>é</svg>"),
            ),
            ("compressed", packed.clone(), Some(SVG)),
            ("compressed, a byte order mark", compress_bytes(&marked), Some(SVG)),
            ("compressed UTF-16", compress_bytes(&utf16), Some(SVG)),
            ("compressed, in many parts", compress_bytes(large.as_bytes()), Some(large.as_str())),
            ("two members", two.clone(), Some(SVG)),
            ("bytes after the last member", [&packed[..], &[0x1f, 0x8b, 0xff, 0xff, 0xff]].concat(), Some(SVG)),
            ("a malformed first header", b"\x1f\x8b\xff\xff\xff".into(), None),
            ("a damaged second member", wrong_sum, None),
            ("a member cut short", two[..two.len() - 4].into(), None),
            ("compressed twice", compress_bytes(&packed), None),
            ("another encoding", b"<svg>\xe9</svg>".into(), None),
        ];
        for (what, bytes, text) in files {
            assert_eq!(svgz::text(&bytes, usize::MAX).ok().as_deref(), text, "{what}, as the shared SVG crate reads it");
            assert_eq!(read_everywhere(what, bytes).ok(), text.map(|text| (text.to_owned(), None)), "{what}");
        }
    }

    /// The text and the warning of `bytes`, which are the same from disk and from memory.
    fn read_everywhere(what: &str, bytes: Vec<u8>) -> Result<(String, Option<String>), String> {
        let read = |file: Source<'_>| read_text(file).map(|read| (read.text.into_owned(), read.warning)).map_err(|e| e.to_string());
        let told = read(Source::Borrowed(&bytes));
        let text = text_of(&bytes).map(Cow::into_owned).map_err(|e| e.to_string());
        assert_eq!(text, told.clone().map(|(text, _)| text), "{what}, its text only");
        let (disk, whole) = on_disk(&bytes, read);
        assert_eq!(disk, told, "{what}, on disk");
        assert!(!whole, "{what}: the whole file is held beside its text");
        assert_eq!(read(Source::Shared(&Arc::new(bytes))), told, "{what}, in memory");
        told
    }

    /// An SVG whose XML declaration holds `declared`, with `art` in it.
    fn declaring(declared: &str, art: &[u8]) -> Vec<u8> {
        [format!("<?xml version=\"1.0\" {declared}?><svg>").as_bytes(), art, b"</svg>"].concat()
    }

    #[test]
    fn a_file_is_read_in_the_encoding_it_names() {
        // The names are more than 200 bytes from the start of the file.
        let [late, late_latin] = ["windows-1252", "ISO-8859-1"].map(|name| format!("{}encoding='{name}'", " ".repeat(300)));
        let files: [(&str, &[u8], &str); _] = [
            (late.as_str(), b"\x80", "\u{20ac}"),
            (late_latin.as_str(), b"\x80\xe9", "\u{80}\u{e9}"),
            ("encoding=\"windows-1250\"", b"\x9c\xe9", "\u{15b}\u{e9}"),
            ("encoding='windows-1251'", b"\xcf\xf0", "\u{41f}\u{440}"),
            ("encoding=\"WINDOWS-1252\"", b"\x80\x93", "\u{20ac}\u{201c}"),
            ("encoding = 'cp1252' standalone='no'", b"\x80", "\u{20ac}"),
            ("encoding=\"KOI8-R\"", b"\xf0\xd2", "\u{41f}\u{440}"),
            ("encoding='Shift_JIS'", b"\x83\x65\x83\x58", "\u{30c6}\u{30b9}"),
            ("encoding=\"ISO-2022-JP\"", b"\x1b$B%F%9\x1b(B", "\u{30c6}\u{30b9}"),
            // ISO 8859-1 has control characters where windows-1252 has others.
            ("encoding=\"ISO-8859-1\"", b"\x80\xe9", "\u{80}\u{e9}"),
            ("encoding=\"CP819\"", b"\x80\xe9", "\u{80}\u{e9}"),
            // The bytes are UTF-8 too, and the name decides.
            ("encoding=\"windows-1252\"", "\u{e9}".as_bytes(), "\u{c3}\u{a9}"),
            ("encoding=\"utf-8\"", "\u{e9}".as_bytes(), "\u{e9}"),
            ("encoding=\"US-ASCII\"", "\u{e9}".as_bytes(), "\u{e9}"),
            ("encoding=\"martian-7\"", "\u{e9}".as_bytes(), "\u{e9}"),
            ("encoding=\"\"", "\u{e9}".as_bytes(), "\u{e9}"),
        ];
        for (declared, art, text) in files {
            let bytes = declaring(declared, art);
            let whole = String::from_utf8(declaring(declared, text.as_bytes())).unwrap();
            assert_eq!(read_everywhere(declared, compress_bytes(&bytes)), Ok((whole.clone(), None)), "{declared}, compressed");
            assert_eq!(read_everywhere(declared, bytes), Ok((whole, None)), "{declared}");
        }
        let instruction = "<?xml-editor encoding=\"windows-1252\"?><svg>\u{e9}</svg>";
        assert_eq!(read_everywhere("no declaration", instruction.into()), Ok((instruction.to_owned(), None)));
    }

    #[test]
    fn bytes_that_are_no_text_in_the_named_encoding_are_replaced_or_refused() {
        // windows-1253 has no character for 0xAA, and no Shift_JIS character is 0x83 before "<".
        for (name, art) in [("windows-1253", b"\xaa"), ("Shift_JIS", b"\x83")] {
            let declared = format!("encoding=\"{name}\"");
            let bytes = declaring(&declared, art);
            let text = String::from_utf8(declaring(&declared, "\u{fffd}".as_bytes())).unwrap();
            let warning = format!("SVG text in the encoding {name} {REPLACED_BYTES}");
            assert!(crate::is_loss(&warning));
            assert_eq!(read_everywhere(name, compress_bytes(&bytes)), Ok((text.clone(), Some(warning.clone()))), "{name}, compressed");
            assert_eq!(read_everywhere(name, bytes), Ok((text, Some(warning))), "{name}");
        }
        for (name, names_it) in [("Martian-7", true), ("UTF-8", false)] {
            let told = read_everywhere(name, declaring(&format!("encoding='{name}'"), b"\xe9")).unwrap_err();
            assert_eq!(told.contains("Martian-7"), names_it, "{told}");
        }
    }

    /// An image in the SVG gives the warning too, once.
    #[test]
    fn an_svg_image_in_another_encoding_is_read() {
        let image = |art: &[u8]| {
            let svg = [
                b"<?xml version='1.0' encoding='windows-1253'?><svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><rect id='".as_slice(),
                art,
                b"' width='9' height='9'/></svg>",
            ]
            .concat();
            let hex: String = svg.iter().map(|b| format!("%{b:02x}")).collect();
            format!("<image width='9' height='9' href='data:image/svg+xml,{hex}'/>")
        };
        let replaced = |images: &[&[u8]]| {
            let images: String = images.iter().map(|art| image(art)).collect();
            let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>{images}</svg>");
            let (_, warnings) = crate::import_with(&svg, &crate::ImportOptions::default()).unwrap();
            warnings.iter().filter(|w| w.contains(REPLACED_BYTES)).count()
        };
        assert_eq!([replaced(&[b"\xe1"]), replaced(&[b"\xaa"]), replaced(&[b"\xaa", b"\xd2"])], [0, 1, 1]);
    }

    #[test]
    fn plain_text_in_memory_is_lent() {
        let declared = "<?xml version='1.0' encoding='windows-1251'?><svg/>";
        for text in [SVG, declared] {
            let read = read_text(Source::Borrowed(text.as_bytes())).unwrap();
            assert!(matches!(read, SvgText { text: Cow::Borrowed(lent), warning: None } if lent == text), "{read:?}");
        }
    }

    #[test]
    fn a_member_that_starts_across_two_parts_is_found() {
        let spaces = vec![b' '; PART - 10_000];
        // Stored without compression, with a file name of `len` bytes that sets its size.
        let member = |len: usize| {
            let mut gz = flate2::GzBuilder::new().filename(vec![b'a'; len]).write(Vec::new(), flate2::Compression::none());
            std::io::Write::write_all(&mut gz, &spaces).unwrap();
            gz.finish().unwrap()
        };
        let first = member(PART - member(1).len());
        assert_eq!(first.len(), PART - 1, "the next member's first byte is the last of the first part");
        let file = [first, compress_bytes(b"<svg/>")].concat();
        let text = on_disk(&file, |file| read_text(file).unwrap().text.into_owned()).0;
        assert_eq!((text.len(), text.trim_start()), (spaces.len() + 6, "<svg/>"));
    }

    #[test]
    fn a_file_that_unpacks_to_too_much_is_refused() {
        let two = [compress_bytes(&[b' '; 600]), compress_bytes(&[b' '; 400])].concat();
        let in_room = |room: Room| on_disk(&two, |file| text_up_to(file, room).map(|read| read.text.len())).0;
        let up_to = |most: u64| in_room(Room::of(Chunks::default(), most));
        assert_eq!(up_to(1000).unwrap(), 1000);
        assert!(matches!(up_to(999), Err(ReadError::Svg(SvgError::TooBig(_)))));
        assert!(matches!(up_to(599), Err(ReadError::Svg(SvgError::TooBig(_)))));

        // Two chunks may unpack to twice as much, while there is the memory for it.
        let two_chunks = |most: u64, free: u64| with_free(Some(free), None, || in_room(Room::of(Chunks::of(2, 1), most)));
        assert_eq!(two_chunks(500, 1 << 40).unwrap(), 1000);
        assert!(matches!(two_chunks(499, 1 << 40), Err(ReadError::Svg(SvgError::TooBig(_)))));
        let short = two_chunks(500, 0).unwrap_err();
        assert!(matches!(short, ReadError::Source(SourceError::Memory)), "{short:?}");
        assert_eq!(two_chunks(1000, 0).unwrap(), 1000, "one chunk's room needs no look at the memory");
    }

    #[test]
    fn an_svgz_file_may_unpack_to_the_limit_for_each_chunk_of_it() {
        assert_eq!([0, 1, PACKED].map(|len| room_of(len).most()), [MAX_SVGZ; 3], "one chunk");
        assert_eq!(room_of(2 * PACKED + 1).most(), 3 * MAX_SVGZ);
    }

    /// A declared encoding counts, though the bytes are UTF-8 too.
    #[test]
    fn text_is_converted_unless_it_is_read_as_utf_8() {
        let latin = r#"<?xml version="1.0" encoding="ISO-8859-1"?><svg/>"#;
        let long = format!("{latin}{}", " ".repeat(300));
        let utf16: Vec<u8> = "\u{feff}<svg/>".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let utf8 = format!("<svg/>{}\u{e9}", " ".repeat(193));
        let texts = [latin.as_bytes(), long.as_bytes(), &utf16, b"<svg>\xe9</svg>", utf8.as_bytes(), b"<svg/>"];
        assert_eq!(texts.map(is_converted), [true, true, true, true, false, false]);

        let named = |name: &str, art: &[u8]| is_converted(&declaring(&format!("encoding='{name}'"), art));
        let converted = [named("windows-1251", b"\xcf"), named("Shift_JIS", b"\x83\x65"), named("ISO-2022-JP", b""), named("cp819", b"\xe9")];
        assert_eq!(converted, [true; 4]);
        assert_eq!([named("windows-1251", b"a"), named("martian-7", b"a")], [false; 2]);
    }

    #[test]
    fn long_text_that_is_not_utf_8_needs_memory_to_decode() {
        let decodes = |free: Option<u64>| with_free(free, None, || room_to_decode(MAX_SVGZ + 1).is_ok());
        let needed = SPARE_MEMORY + 3 * (MAX_SVGZ + 1);
        assert_eq!([Some(needed), Some(needed - 1), None].map(decodes), [true, false, true]);
    }

    #[test]
    fn a_cancel_stops_unpacking_in_progress() {
        thread_local! {
            static CALLS: Cell<usize> = const { Cell::new(0) };
        }

        let packed = compress_bytes(&vec![b' '; 5 * STEP]);
        let check: Check = || {
            let calls = CALLS.get() + 1;
            CALLS.set(calls);
            if calls == 3 { Err(SourceError::Cancelled) } else { Ok(()) }
        };
        let read = unpacked(Source::Borrowed(&packed), Room::of(Chunks::default(), 5 * STEP as u64), check);
        assert!(matches!(read, Err(ReadError::Source(SourceError::Cancelled))), "{read:?}");
        assert_eq!(CALLS.get(), 3);
    }

    /// A cancel or a change of the file isn't taken for damaged data, wherever it comes.
    #[test]
    fn a_cancel_and_a_changed_file_end_the_read() {
        let packed = compress_bytes(noise(6 << 20).as_bytes());
        assert!(packed.len() > 2 << 20, "the file is read in several parts after the first report");
        // The progress is first reported once all of this one is read, before most of it is unpacked.
        let short = compress_bytes(&vec![b' '; 5 * STEP]);
        assert!(short.len() < PART);
        for bytes in [&packed, &short] {
            let token = CancelToken::new();
            let raised = token.clone();
            let sink: ProgressSink = Rc::new(move |_, _, _| raised.cancel());
            let (read, _) = on_disk(bytes, |file| scope(&token, Some(sink), || read_text(file).map(|read| read.text.len())));
            assert!(matches!(read, Err(ReadError::Source(SourceError::Cancelled))), "{read:?}");
        }

        let dir = TempDir::new("svg-read-changed");
        let path = dir.join("art.svgz");
        std::fs::write(&path, &packed).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let cut = Cell::new(false);
        let sink: ProgressSink = Rc::new(move |_, _, _| {
            if !cut.replace(true) {
                std::fs::File::options().write(true).open(&path).unwrap().set_len(1 << 10).unwrap();
            }
        });
        let read = scope(&CancelToken::new(), Some(sink), || read_text(Source::File(&file)).map(|read| read.text.len()));
        assert!(matches!(read, Err(ReadError::Source(SourceError::Changed))), "{read:?}");
    }
}
