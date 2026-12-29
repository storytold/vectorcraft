//! Operand values, and the dictionaries the editing data writes postfix: `/Type :` opens one,
//! `values key ,` adds an entry (a type name such as `/Real` may stand before the key; in an
//! `/Array` there is no key), `;` closes it (after a last `values /key` entry, or a bare value: its
//! content), leaving it as a value.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use vectorcraft_color::Color;
use vectorcraft_color::gradient::TintSource;

use super::paint::{Global, Named};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum V {
    Num(f64),
    Str(Vec<u8>),
    Name(String),
    Arr(Vec<V>),
    Obj(Rc<Obj>),
    /// `[`, until its `]`.
    Mark,
}

impl V {
    pub fn num(&self) -> Option<f64> {
        match self {
            V::Num(v) => Some(*v),
            _ => None,
        }
    }
    pub fn obj(&self) -> Option<&Obj> {
        match self {
            V::Obj(o) => Some(o),
            _ => None,
        }
    }
    /// A string's or name's text.
    pub fn text(&self) -> Option<String> {
        match self {
            V::Str(s) => Some(text(s)),
            V::Name(n) => Some(n.clone()),
            _ => None,
        }
    }
}

/// Text from the data's bytes: UTF-8, else Windows-1252 (Latin-1 for its gaps).
pub(super) fn text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|b| cp1252(*b)).collect(),
    }
}

/// The encoding names in the editing data that aren't UTF-8 are read in (layers, objects,
/// artboards, colors, gradients, patterns, graphic styles, swatches, brushes, symbols, variables
/// and data sets, and data sets' text values and graph labels). Legacy files store them in the code
/// page of the system that wrote them and don't say which.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NameEncoding {
    /// Windows-1252, Latin-1 for its gaps.
    #[default]
    Windows1252,
    /// Mac OS Roman.
    Macintosh,
    /// Korean: Windows code page 949 (EUC-KR and Unified Hangul Code).
    Korean,
    /// Japanese: Shift_JIS (Windows code page 932).
    ShiftJis,
    /// Simplified Chinese: GBK (Windows code page 936).
    Gbk,
    /// Traditional Chinese: Big5 (Windows code page 950).
    Big5,
}

impl NameEncoding {
    /// The labels [`NameEncoding::from_label`] reads, one for each encoding.
    pub const LABELS: [&str; 6] = ["windows-1252", "macintosh", "windows-949", "shift_jis", "gbk", "big5"];

    /// The encoding with label `label` (any case): one of [`Self::LABELS`], or `euc-kr` for
    /// [`NameEncoding::Korean`].
    pub fn from_label(label: &str) -> Option<Self> {
        let label = label.trim().to_ascii_lowercase();
        Some(match label.as_str() {
            "windows-1252" => Self::Windows1252,
            "macintosh" => Self::Macintosh,
            "windows-949" | "euc-kr" => Self::Korean,
            "shift_jis" => Self::ShiftJis,
            "gbk" => Self::Gbk,
            "big5" => Self::Big5,
            _ => return None,
        })
    }

    /// The encoding's label, as [`Self::LABELS`] gives it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Windows1252 => "windows-1252",
            Self::Macintosh => "macintosh",
            Self::Korean => "windows-949",
            Self::ShiftJis => "shift_jis",
            Self::Gbk => "gbk",
            Self::Big5 => "big5",
        }
    }

    /// `bytes` as text: UTF-8 as it is, else read in this encoding, with each sequence it doesn't
    /// define as U+FFFD (Windows-1252 defines every byte).
    fn decode(self, bytes: &[u8]) -> Decoded {
        if let Ok(s) = std::str::from_utf8(bytes) {
            return Decoded { text: s.to_string(), fallback: false, replaced: false };
        }
        let other = match self {
            Self::Windows1252 => return Decoded { text: bytes.iter().map(|b| cp1252(*b)).collect(), fallback: true, replaced: false },
            Self::Macintosh => encoding_rs::MACINTOSH,
            Self::Korean => encoding_rs::EUC_KR,
            Self::ShiftJis => encoding_rs::SHIFT_JIS,
            Self::Gbk => encoding_rs::GBK,
            Self::Big5 => encoding_rs::BIG5,
        };
        let (text, replaced) = other.decode_without_bom_handling(bytes);
        Decoded { text: text.into_owned(), fallback: true, replaced }
    }

    /// [`NameEncoding::decode`] as the text, whether the bytes weren't UTF-8, and whether some
    /// weren't valid in the encoding either.
    pub(super) fn decoded(self, bytes: &[u8]) -> (String, bool, bool) {
        let d = self.decode(bytes);
        (d.text, d.fallback, d.replaced)
    }
}

/// A name's hash, for counting the names past the notes and for shortened names
/// ([`short_swatch_name`], [`super::plates::numbered`]).
pub(super) fn hash(name: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    h.finish()
}

/// Bytes read as text by [`NameEncoding::decode`].
struct Decoded {
    text: String,
    /// The bytes weren't UTF-8.
    fallback: bool,
    /// Some weren't valid in the encoding either, and became U+FFFD.
    replaced: bool,
}

/// Most names that weren't UTF-8 each named in a note; the rest are counted in one.
const MAX_NAME_NOTES: usize = 3;
/// Most other names counted (the count stops there).
const MAX_NAMES_COUNTED: usize = 10_000;
/// Most bytes read of the name of a swatch, gradient or pattern, since each paint and gradient stop
/// that uses it holds a copy of it. VectorCraft's own limit.
pub(crate) const MAX_SWATCH_NAME: usize = 1024;
/// The note when [`MAX_SWATCH_NAME`] shortened a name.
pub(crate) const SWATCH_NAMES_SHORTENED: &str = "swatch names past VectorCraft's length limit were shortened";

/// `name`, longer than [`MAX_SWATCH_NAME`] bytes, shortened to them; None for one that fits. It ends
/// with a hash of the whole name, so two long names that start alike stay apart. A shortened name is
/// read as it is, so it stays the same when a file saved with it is opened again. A color whose own
/// name is that text shares its swatch.
pub fn short_swatch_name(name: &str) -> Option<String> {
    if name.len() <= MAX_SWATCH_NAME {
        return None;
    }
    let end = format!(" {:016x}", hash(name));
    let start = name.floor_char_boundary(MAX_SWATCH_NAME - end.len());
    Some(format!("{}{end}", &name[..start]))
}

/// The part of `base` that goes before a number ([`numbered_name`]): all of it, or as much as leaves
/// room for any number within [`MAX_SWATCH_NAME`].
pub(super) fn numbered_stem(base: &str) -> &str {
    // A space and the 20 digits of the largest number.
    &base[..base.floor_char_boundary(MAX_SWATCH_NAME - 21)]
}

/// "`base` `number`", a long `base` cut as [`numbered_stem`] does, so reading the name again leaves it
/// as it is. Long names that start alike share their numbers.
pub(super) fn numbered_name(base: &str, number: usize) -> String {
    format!("{} {number}", numbered_stem(base))
}

/// Internal suffix on a shortened part of a paint name. Even after rounding down to a
/// UTF-8 boundary, the suffix puts the part over [`MAX_SWATCH_NAME`], distinguishing it
/// from an unshortened part.
const CUT: &str = " cut";

/// `part` of a name ([`Names::paint`]) as [`short_swatch_name`] left it, and whether that shortened it.
fn cut_part(part: &str) -> (&str, bool) {
    match part.strip_suffix(CUT) {
        Some(short) if part.len() > MAX_SWATCH_NAME => (short, true),
        _ => (part, false),
    }
}

/// The part of the gradient or pattern name `name` ([`Names::paint`]) that is shown, the one before its
/// first newline, and whether it was shortened.
pub(super) fn paint_shown(name: &str) -> (&str, bool) {
    cut_part(name.split_once('\n').map_or(name, |(shown, _)| shown))
}

/// Whether the file name can be used as-is as the gradient or pattern's display name.
pub(super) fn paint_shown_whole(name: &str) -> bool {
    !name.contains('\n') && !paint_shown(name).1
}

/// The gradient or pattern name `name` ([`Names::paint`]) as text, within [`MAX_SWATCH_NAME`] before
/// its first newline and after it.
pub(super) fn paint_text(name: &str) -> String {
    match name.split_once('\n') {
        Some((shown, apart)) => format!("{}\n{}", cut_part(shown).0, cut_part(apart).0),
        None => cut_part(name).0.to_string(),
    }
}

/// Whether a part of the gradient or pattern name `name` ([`Names::paint`]) was shortened. An object's
/// name can be the same text without having been.
fn paint_cut(name: &str) -> bool {
    name.splitn(2, '\n').any(|part| cut_part(part).1)
}

/// The hash of the gradient or pattern name `name` ([`Names::paint`]): [`hash`], except for a shortened
/// one, whose hash is not that of an object's name of the same text.
fn paint_hash(name: &str) -> u64 {
    let h = hash(name);
    if paint_cut(name) { !h } else { h }
}

/// What a name was read as, one bit for each. An object or a pattern can have the name of a gradient that
/// isn't used, and the note on the name of one doesn't stay for the other.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ReadAs(u8);

impl ReadAs {
    /// A gradient's name ([`Names::paint`]).
    pub const GRADIENT: Self = Self(1);
    /// A pattern's name.
    pub const PATTERN: Self = Self(2);
    /// The name a palette gives the swatch of a gradient or pattern.
    pub const LABEL: Self = Self(4);
    /// Another name: an object's, a layer's or a color's.
    const OTHER: Self = Self(8);

    /// The name of a gradient or pattern, as `kind` says.
    pub fn of(kind: Global) -> Self {
        match kind {
            Global::Gradient => Self::GRADIENT,
            Global::Pattern => Self::PATTERN,
        }
    }

    /// Whether [`Names::paint`] read it.
    fn paint(self) -> bool {
        self.0 & !Self::OTHER.0 != 0
    }

    fn add(&mut self, more: Self) {
        self.0 |= more.0;
    }

    /// What it is still read as where the names in use are read as `used`; `None` when it is none of
    /// them.
    fn among(self, used: Self) -> Option<Self> {
        let kept = self.0 & used.0;
        (kept != 0).then_some(Self(kept))
    }
}

/// A name that wasn't UTF-8.
#[derive(Clone, Debug, PartialEq)]
struct NameNote {
    /// The name as read, with the marks of a shortened gradient or pattern name.
    name: String,
    /// Parts of it weren't valid in the encoding either.
    replaced: bool,
    read_as: ReadAs,
}

impl NameNote {
    /// Whether the name has the marks of a shortened gradient or pattern name.
    fn marked(&self) -> bool {
        self.read_as.paint() && paint_cut(&self.name)
    }
}

/// The names that [`Names`] shortened.
#[derive(Debug, Default)]
pub(super) struct Shortened {
    /// The hashes ([`paint_hash`]) of the color swatches' names and of the palette swatches' own, as they
    /// are after they were shortened: at most one for each name of more than [`MAX_SWATCH_NAME`] in the
    /// data.
    names: HashSet<u64>,
    /// The shown part of a gradient's or pattern's name was shortened. Which names those got in the
    /// document is known where they are given ([`super::paint::ShownNames::shortened`]).
    paint: bool,
}

impl Shortened {
    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && !self.paint
    }
}

/// The names read in a [`NameEncoding`], and the notes on those that weren't UTF-8: one for each
/// name (the first [`MAX_NAME_NOTES`]), then one counting the others (up to
/// [`MAX_NAMES_COUNTED`]). With them, what a named color needs beside its own operands: the
/// document's color model and the CMYK colors of its named colors.
#[derive(Debug, Default)]
pub struct Names {
    pub encoding: NameEncoding,
    /// The first names that weren't UTF-8.
    noted: Vec<NameNote>,
    /// The others, by hash ([`paint_hash`] for a gradient's or pattern's).
    more: HashMap<u64, ReadAs>,
    /// The names that [`Self::swatch`] and [`Self::paint`] shortened.
    shortened: Shortened,
    /// The document is CMYK (`%AI9_ColorModel: 2`): a named color defined in RGB takes the CMYK
    /// values the file gives beside its RGB ones.
    pub(super) cmyk: bool,
    /// The color each named color of a CMYK document has, by name ([`Names::add_inks`]).
    pub(super) inks: Arc<HashMap<String, Color>>,
    /// The RGB color that the file defines each spot ink of a CMYK document in, by name, where it gives
    /// CMYK values beside it ([`Names::tint_source`]).
    pub(super) sources: Arc<HashMap<String, Color>>,
    /// The names of the global process colors of a CMYK document ([`Names::is_process`]).
    pub(super) process: Arc<HashSet<String>>,
    /// Those of them that are process colors because a mesh says so, until the type colors are known
    /// ([`Names::type_before_mesh`]).
    pub(super) process_of_mesh: HashSet<String>,
}

impl Names {
    pub fn new(encoding: NameEncoding) -> Self {
        Self { encoding, ..Self::default() }
    }

    /// Give each name that only a mesh makes a process color the kind of the first of the type colors
    /// `of_type` that has it: a type color defines the swatch it shares with a mesh's process color.
    pub(super) fn type_before_mesh(&mut self, of_type: &[Named]) {
        let mut of_mesh = std::mem::take(&mut self.process_of_mesh);
        for n in of_type {
            if of_mesh.remove(&n.name) && n.spot {
                Arc::make_mut(&mut self.process).remove(&n.name);
            }
        }
    }

    /// Take the colors `inks` of named colors, by name, for names that have none yet. Only a CMYK
    /// document needs them.
    pub(super) fn add_inks(&mut self, inks: impl Iterator<Item = (String, Color)>) {
        if self.cmyk {
            let kept = Arc::make_mut(&mut self.inks);
            for (name, color) in inks {
                kept.entry(name).or_insert(color);
            }
        }
    }

    /// Keep RGB tint sources paired with the CMYK colors already recorded for their names.
    pub(super) fn add_sources(&mut self, sources: impl Iterator<Item = (String, Color, Color)>) {
        for (name, shown, rgb) in sources {
            if self.inks.get(&name) == Some(&shown) && matches!(shown, Color::Cmyk { .. }) {
                Arc::make_mut(&mut self.sources).entry(name).or_insert(rgb);
            }
        }
    }

    /// The names for a reader of part of the same data: these without their notes.
    pub(super) fn part(&self) -> Self {
        Self {
            encoding: self.encoding,
            cmyk: self.cmyk,
            inks: self.inks.clone(),
            sources: self.sources.clone(),
            process: self.process.clone(),
            ..Self::default()
        }
    }

    /// The CMYK color of the spot ink `name`, shortened as [`Names::swatch`] does, and the RGB color its
    /// tints are mixed from, for an ink of a CMYK document that the file defines in both.
    pub(super) fn tint_source(&self, name: &str) -> Option<TintSource> {
        let (shown, ink) = (*self.inks.get(name)?, *self.sources.get(name)?);
        matches!(shown, Color::Cmyk { .. }).then_some(TintSource { shown, ink })
    }

    /// The color of the named color `name`, read without a note, when that is a CMYK one. The colors
    /// are kept by names shortened as [`Names::swatch`] does.
    pub(super) fn ink(&self, name: &V) -> Option<Color> {
        let find = |name: &str| match short_swatch_name(name) {
            Some(short) => self.inks.get(&short),
            None => self.inks.get(name),
        };
        let color = match name {
            V::Str(s) => find(&self.quiet(s)),
            V::Name(n) => find(n),
            _ => None,
        };
        color.copied().filter(|c| matches!(c, Color::Cmyk { .. }))
    }

    /// Is `name`, shortened as [`Names::swatch`] does, a global process color, which a gradient stop
    /// names as it does an ink?
    pub(super) fn is_process(&self, name: &str) -> bool {
        self.process.contains(name)
    }

    /// `bytes` read in the encoding, without a note (a list or a parameter string that repeats
    /// names noted where they are defined).
    pub fn quiet(&self, bytes: &[u8]) -> String {
        self.encoding.decode(bytes).text
    }

    /// A string's or name's text as a name: a string that isn't UTF-8 read in the encoding,
    /// with a note.
    pub(super) fn text(&mut self, v: &V) -> Option<String> {
        match v {
            V::Str(s) => Some(self.bytes(s)),
            V::Name(n) => Some(n.clone()),
            _ => None,
        }
    }

    /// `bytes` read as a name (see [`Names::text`]).
    pub fn bytes(&mut self, bytes: &[u8]) -> String {
        let d = self.encoding.decode(bytes);
        if d.fallback {
            self.note(&d.text, d.replaced);
        }
        d.text
    }

    /// [`Names::text`] for the name of a color swatch: shortened past [`MAX_SWATCH_NAME`]
    /// ([`short_swatch_name`]), with a note. The notes are on the name as it is after that.
    pub(super) fn swatch(&mut self, v: &V) -> Option<String> {
        match v {
            V::Str(s) => Some(self.swatch_bytes(s)),
            V::Name(n) => Some(self.short(n.clone())),
            _ => None,
        }
    }

    /// `bytes` read as a name of any length, without a note.
    pub(super) fn whole_bytes(&self, bytes: &[u8]) -> String {
        self.encoding.decode(bytes).text
    }

    /// `bytes` read as the name of a color swatch (see [`Names::swatch`]).
    pub(super) fn swatch_bytes(&mut self, bytes: &[u8]) -> String {
        let d = self.encoding.decode(bytes);
        let name = self.short(d.text);
        if d.fallback {
            self.note(&name, d.replaced);
        }
        name
    }

    fn short(&mut self, name: String) -> String {
        let Some(short) = short_swatch_name(&name) else { return name };
        self.shortened.names.insert(hash(&short));
        short
    }

    /// [`Names::text`] for the name of a gradient or pattern: the part before its first newline, which
    /// is the name shown, shortened as [`Names::swatch`] does, and what follows it, which tells
    /// objects of the same shown name apart, shortened the same way without a note. A shortened part
    /// ends with [`CUT`], so no other name in the file reads as the same. [`paint_text`] gives the name
    /// without it. `read_as`: what it names, for the note on a name that isn't UTF-8.
    pub(super) fn paint(&mut self, v: &V, read_as: ReadAs) -> Option<String> {
        match v {
            V::Str(s) => Some(self.paint_bytes(s, read_as)),
            V::Name(n) => Some(self.short_paint(n.clone())),
            _ => None,
        }
    }

    /// `bytes` read as the name of a gradient or pattern (see [`Names::paint`]).
    pub(super) fn paint_bytes(&mut self, bytes: &[u8], read_as: ReadAs) -> String {
        let d = self.encoding.decode(bytes);
        let name = self.short_paint(d.text);
        if d.fallback {
            self.note_name(&name, d.replaced, read_as);
        }
        name
    }

    fn short_paint(&mut self, name: String) -> String {
        let part = |part: &str| short_swatch_name(part).map(|short| short + CUT);
        let (shown, apart) = name.split_once('\n').map_or((name.as_str(), None), |(shown, apart)| (shown, Some(apart)));
        let (short, short_apart) = (part(shown), apart.and_then(part));
        self.shortened.paint |= short.is_some();
        if short.is_none() && short_apart.is_none() {
            return name;
        }
        let shown = short.as_deref().unwrap_or(shown);
        match short_apart.as_deref().or(apart) {
            Some(apart) => format!("{shown}\n{apart}"),
            None => shown.to_string(),
        }
    }

    /// The names shortened so far, taken out until [`Self::keep_shortened`] puts them back.
    pub(super) fn take_shortened(&mut self) -> Shortened {
        std::mem::take(&mut self.shortened)
    }

    /// Restore the previous shortening notes and add the names retained by the palette.
    pub(super) fn keep_shortened<'a>(&mut self, before: Shortened, kept: impl Iterator<Item = &'a str>) {
        self.shortened = before;
        // A color's name fits the limit, so only a gradient's or pattern's has the marks.
        self.shortened.names.extend(kept.map(paint_hash));
    }

    /// Note that a gradient or pattern in use has a shortened name.
    pub(super) fn note_shortened_paint(&mut self) {
        self.shortened.paint = true;
    }

    /// The first text value of `o`'s entry `key`, as a name.
    pub(super) fn entry(&mut self, o: &Obj, key: &str) -> Option<String> {
        let v = o.get(key)?.iter().find(|v| matches!(v, V::Str(_)))?;
        self.text(v)
    }

    /// The name the XML id in `id` (an `AI10_ArtUID`) gives its object ([`xml_name`]): a string that
    /// isn't UTF-8 is read in the encoding, with a note on the name.
    pub(super) fn xml_id_name(&mut self, id: &Obj) -> Option<String> {
        match id.content.iter().find(|v| matches!(v, V::Str(_) | V::Name(_)))? {
            V::Str(bytes) => {
                let d = self.encoding.decode(bytes);
                let name = xml_name(&d.text);
                if d.fallback {
                    self.note(&name, d.replaced);
                }
                Some(name)
            }
            v => v.text().map(|t| xml_name(&t)),
        }
    }

    /// A note on `name`, which wasn't UTF-8 (`replaced`: parts of it weren't valid in the encoding
    /// either).
    pub(super) fn note(&mut self, name: &str, replaced: bool) {
        self.note_name(name, replaced, ReadAs::OTHER);
    }

    /// A note on `name`, read as `read_as`: one for a gradient's or pattern's name and an object's of the
    /// same text, unless the first was shortened and so isn't shown as that text.
    fn note_name(&mut self, name: &str, replaced: bool, read_as: ReadAs) {
        let marked = read_as.paint() && paint_cut(name);
        if let Some(noted) = self.noted.iter_mut().find(|n| n.name == name && n.marked() == marked) {
            noted.read_as.add(read_as);
        } else if self.noted.len() < MAX_NAME_NOTES {
            self.noted.push(NameNote { name: name.to_string(), replaced, read_as });
        } else {
            self.count(if read_as.paint() { paint_hash(name) } else { hash(name) }, read_as);
        }
    }

    /// Count the name of hash `h`, read as `read_as`, once.
    fn count(&mut self, h: u64, read_as: ReadAs) {
        if let Some(counted) = self.more.get_mut(&h) {
            counted.add(read_as);
        } else if self.more.len() < MAX_NAMES_COUNTED {
            self.more.insert(h, read_as);
        }
    }

    /// Take the notes of `other`, a reader's for part of the same data.
    pub fn absorb(&mut self, other: Names) {
        self.shortened.names.extend(other.shortened.names);
        self.shortened.paint |= other.shortened.paint;
        for n in other.noted {
            self.note_name(&n.name, n.replaced, n.read_as);
        }
        for (h, read_as) in other.more {
            self.count(h, read_as);
        }
    }

    /// Take the notes of `other` on the names in `used` and on the gradient and pattern names
    /// ([`Self::paint`]) in `paints` (names read but then not used, such as the layers of data whose
    /// layers aren't used, left out). The note on a gradient's or pattern's name stays only for one in
    /// `paints` that is read as the same, and the note on another name only for one in `used`. Which
    /// gradients and patterns in use have shortened names isn't known here
    /// ([`Self::note_shortened_paint`]).
    pub(super) fn absorb_among(&mut self, other: Names, used: &[&str], paints: &[(ReadAs, &str)]) {
        for n in other.noted {
            let name = n.name.as_str();
            let mut of = if used.contains(&name) { ReadAs::OTHER } else { ReadAs::default() };
            paints.iter().filter(|(_, paint)| *paint == name).for_each(|(read_as, _)| of.add(*read_as));
            if let Some(read_as) = n.read_as.among(of) {
                self.note_name(name, n.replaced, read_as);
            }
        }
        let used = used.iter().map(|n| (hash(n), ReadAs::OTHER));
        for (h, of) in used.chain(paints.iter().map(|(read_as, n)| (paint_hash(n), *read_as))) {
            if let Some(read_as) = other.more.get(&h).and_then(|r| r.among(of)) {
                self.count(h, read_as);
            }
            if other.shortened.names.contains(&h) {
                self.shortened.names.insert(h);
            }
        }
    }

    /// The notes on the names that weren't UTF-8 and on shortened ones.
    pub fn notes(&self) -> Vec<String> {
        let label = self.encoding.label();
        let mut out: Vec<String> = self
            .noted
            .iter()
            .map(|n| {
                let text = n.marked().then(|| paint_text(&n.name));
                let name = text.as_deref().unwrap_or(&n.name);
                if n.replaced {
                    format!(
                        "the name `{name}` isn't UTF-8, and parts of it aren't valid {label} either: open the file with another legacyNameEncoding"
                    )
                } else {
                    format!("the name `{name}` isn't UTF-8 and was read as {label}: if it looks wrong, open the file with another legacyNameEncoding")
                }
            })
            .collect();
        if !self.more.is_empty() {
            out.push(format!("more names that aren't UTF-8 were read as {label} ({count})", count = self.more.len()));
        }
        if !self.shortened.is_empty() {
            out.push(SWATCH_NAMES_SHORTENED.into());
        }
        out
    }
}

fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—',
        '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9f => HIGH.get(usize::from(b - 0x80)).copied().unwrap_or('?'),
        _ => char::from(b),
    }
}

/// A dictionary.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Obj {
    pub ty: String,
    /// Entries in order: the key (`None` in an array) and the values before it.
    pub entries: Vec<(Option<String>, Vec<V>)>,
    /// Values closed without a key.
    pub content: Vec<V>,
    /// Vector art enclosed by `X=` … `X+` in an opacity-mask dictionary.
    pub art: Option<std::sync::Arc<vectorcraft_doc::Node>>,
    /// What that art has that isn't read, reported once the mask is known to be enabled.
    pub unread: Vec<String>,
    /// How much that art has that the reader counts as skipped, for the groups around the mask's object.
    pub skipped: usize,
    /// Whether that art lacks something the file has in it.
    pub partly_read: bool,
    /// The warnings about that art, given once the mask is known to be enabled.
    pub notes: Vec<&'static str>,
    /// Where the ASCII85 data of a `/Binary` dictionary is in the editing data (the first).
    pub data: Option<std::ops::Range<usize>>,
}

impl Obj {
    /// The values of entry `key` (the first one).
    pub fn get(&self, key: &str) -> Option<&[V]> {
        self.entries.iter().find(|(k, _)| k.as_deref() == Some(key)).map(|(_, v)| v.as_slice())
    }
    /// The numbers of entry `key`.
    pub fn nums(&self, key: &str) -> Vec<f64> {
        self.get(key).unwrap_or_default().iter().filter_map(V::num).collect()
    }
    /// The first text value of entry `key`.
    pub fn text(&self, key: &str) -> Option<String> {
        self.get(key)?.iter().find(|v| matches!(v, V::Str(_))).and_then(V::text)
    }
    /// The dictionary value of entry `key`.
    pub fn obj(&self, key: &str) -> Option<&Obj> {
        self.get(key)?.iter().find_map(V::obj)
    }
    /// The dictionaries an array holds, in order.
    pub fn items(&self) -> impl Iterator<Item = &Obj> {
        self.entries.iter().flat_map(|(_, v)| v.iter()).chain(self.content.iter()).filter_map(V::obj)
    }
    /// The first text of the content.
    pub fn content_text(&self) -> Option<String> {
        self.content.iter().find_map(V::text)
    }
    /// The XML id (`AI10_ArtUID`) in an object's or a layer's dictionary, unless it is empty.
    pub fn xml_uid(&self) -> Option<String> {
        self.obj("AI10_ArtUID").and_then(Obj::content_text).filter(|u| !u.is_empty())
    }
}

/// Add the values on `stack` above `base` to `o` as one entry (`,`): the last is the key, except
/// in an array.
pub(super) fn add_entry(o: &mut Obj, stack: &mut Vec<V>, base: usize) {
    let mut vals: Vec<V> = stack.drain(base.min(stack.len())..).collect();
    if o.ty == "Array" {
        o.entries.push((None, vals));
        return;
    }
    let key = match vals.last() {
        Some(V::Str(_) | V::Name(_)) => vals.pop().and_then(|k| k.text()),
        _ => None,
    };
    o.entries.push((key, vals));
}

/// Close `o` (`;`): a last entry ending with a name is an entry, other values are its content.
pub(super) fn close(o: &mut Obj, stack: &mut Vec<V>, base: usize) {
    if stack.len() <= base {
        return;
    }
    if o.ty != "Array" && matches!(stack.last(), Some(V::Name(_))) {
        add_entry(o, stack, base);
    } else {
        let vals: Vec<V> = stack.drain(base.min(stack.len())..).collect();
        o.content.extend(vals);
    }
}

/// An object name from its XML id (`AI10_ArtUID`).
pub(super) fn xml_name(id: &str) -> String {
    vectorcraft_doc::xml_id::to_object_name(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_xml_ids() {
        assert_eq!(xml_name("Layer_1"), "Layer 1");
        assert_eq!(xml_name("My_Rect__x23_2"), "My Rect #2");
        assert_eq!(xml_name("_x31_abc__x28_paren_x29_"), "1abc (paren)");
        assert_eq!(xml_name("Ünï_日本"), "Ünï 日本");
        assert_eq!(xml_name("S_00000092429200007574234970000005974767392385616558_"), "S");
        assert_eq!(xml_name("a_x_"), "a x ");
        assert_eq!(xml_name("_xD800_"), " xD800 ");
    }

    #[test]
    fn entries_and_content() {
        let mut o = Obj { ty: "XMLUID".into(), ..Obj::default() };
        let mut st = vec![V::Num(9.0), V::Str(b"Main".to_vec())];
        close(&mut o, &mut st, 1);
        assert_eq!(o.content_text().as_deref(), Some("Main"));
        assert_eq!(st, vec![V::Num(9.0)]);
        let mut d = Obj { ty: "Dictionary".into(), ..Obj::default() };
        let mut st = vec![V::Num(1.0), V::Num(2.0), V::Name("RealPoint".into()), V::Str(b"P".to_vec())];
        add_entry(&mut d, &mut st, 0);
        let mut st = vec![V::Name("Def".into())];
        close(&mut d, &mut st, 0);
        assert_eq!(d.nums("P"), vec![1.0, 2.0]);
        assert_eq!(d.get("Def"), Some(&[][..]));
        let mut a = Obj { ty: "Array".into(), ..Obj::default() };
        let mut st = vec![V::Obj(Rc::new(d.clone()))];
        add_entry(&mut a, &mut st, 0);
        assert_eq!(a.items().count(), 1);
    }

    #[test]
    fn latin_text() {
        assert_eq!(text(b"caf\xe9 \x80"), "café €");
        assert_eq!(text("ü".as_bytes()), "ü");
    }

    /// The default reads every byte as Windows-1252 does, the five bytes it leaves undefined as the
    /// C1 controls of Latin-1, as `text` always has.
    #[test]
    fn names_default_to_windows_1252_with_latin_1_in_its_gaps() {
        let all: Vec<u8> = (0x80..=0xff).collect();
        let mut names = Names::default();
        assert_eq!(names.bytes(&all), text(&all));
        let gaps: String = [0x81u8, 0x8d, 0x8f, 0x90, 0x9d].iter().map(|b| names.bytes(&[*b])).collect();
        assert_eq!(gaps, "\u{81}\u{8d}\u{8f}\u{90}\u{9d}");
        assert_eq!(names.bytes(b"\x80\x9f"), "€Ÿ");
    }

    /// A name that is UTF-8 is read as it is in every encoding, without a note.
    #[test]
    fn utf8_names_need_no_encoding() {
        for label in NameEncoding::LABELS {
            let mut names = Names::new(NameEncoding::from_label(label).unwrap());
            assert_eq!(names.bytes("레이어 1".as_bytes()), "레이어 1");
            assert_eq!(names.text(&V::Str(b"Layer 1".to_vec())).as_deref(), Some("Layer 1"));
            assert!(names.notes().is_empty(), "{label}");
        }
    }

    /// Each encoding reads the bytes of a name written in it.
    #[test]
    fn names_in_each_encoding() {
        for (label, bytes, want) in [
            ("windows-1252", &b"Caf\xe9"[..], "Café"),
            ("macintosh", b"Caf\x8e", "Café"),
            ("windows-949", b"\xb7\xb9\xc0\xcc\xbe\xee 1", "레이어 1"),
            ("euc-kr", b"\xb7\xb9\xc0\xcc\xbe\xee 1", "레이어 1"),
            ("shift_jis", b"\x83\x8c\x83\x43\x83\x84\x81\x5b 1", "レイヤー 1"),
            ("gbk", b"\xcd\xbc\xb2\xe3 1", "图层 1"),
            ("big5", b"\xb9\xcf\xbch 1", "圖層 1"),
        ] {
            let mut names = Names::new(NameEncoding::from_label(label).unwrap());
            assert_eq!(names.bytes(bytes), want, "{label}");
            assert_eq!(
                names.notes(),
                vec![format!(
                    "the name `{want}` isn't UTF-8 and was read as {}: if it looks wrong, open the file with another legacyNameEncoding",
                    names.encoding.label()
                )]
            );
        }
        assert_eq!(NameEncoding::from_label(" Windows-949 "), Some(NameEncoding::Korean));
        assert_eq!(NameEncoding::from_label("utf-8"), None);
        for label in NameEncoding::LABELS {
            assert_eq!(NameEncoding::from_label(label).map(NameEncoding::label), Some(label));
        }
    }

    /// The Korean bytes read by default come in as Windows-1252, with a note naming what they
    /// became.
    #[test]
    fn korean_bytes_by_default_come_in_as_windows_1252_with_a_note() {
        let mut names = Names::default();
        let name = names.bytes(b"\xb7\xb9\xc0\xcc\xbe\xee 1");
        assert_eq!(name, "·¹ÀÌ¾î 1");
        assert_eq!(
            names.notes(),
            vec!["the name `·¹ÀÌ¾î 1` isn't UTF-8 and was read as windows-1252: if it looks wrong, open the file with another legacyNameEncoding"]
        );
    }

    /// A swatch name is read up to its limit, to the end of a character, names that start alike stay
    /// apart, and one note says that names were shortened.
    #[test]
    fn long_swatch_names_are_shortened_with_a_note() {
        let mut names = Names::default();
        let longest = "x".repeat(MAX_SWATCH_NAME);
        assert_eq!(names.swatch_bytes(longest.as_bytes()), longest);
        assert!(names.notes().is_empty());
        let (long, accented) = (format!("{longest}y"), "é".repeat(MAX_SWATCH_NAME));
        let short = names.swatch_bytes(long.as_bytes());
        assert_eq!((short.len(), &short[..MAX_SWATCH_NAME - 17]), (MAX_SWATCH_NAME, &longest[17..]));
        assert_eq!(names.swatch(&V::Name(long.clone())).as_deref(), Some(short.as_str()));
        assert_ne!(names.swatch_bytes(format!("{longest}z").as_bytes()), short);
        // `é` is two bytes: one that only its first byte fits is left out.
        let accents = names.swatch_bytes(accented.as_bytes());
        assert_eq!(accents.len(), MAX_SWATCH_NAME - 1);
        assert_eq!(accents.chars().filter(|&c| c == 'é').count(), (MAX_SWATCH_NAME - 18) / 2);
        let mut all = Names::default();
        all.absorb(names);
        assert_eq!(all.notes(), [SWATCH_NAMES_SHORTENED]);
        // A shortened name read again, from a file saved with it, stays as it is, without a note.
        let mut again = Names::default();
        assert_eq!(again.swatch_bytes(short.as_bytes()), short);
        assert!(again.notes().is_empty());
        // Of names read apart, the note comes with a shortened one that is used, and not with one that
        // only has the length and the end of a shortened name.
        let alike = format!("{} 0123456789abcdef", &longest[17..]);
        assert_eq!(alike.len(), short.len());
        for (used, notes) in [
            ("Red", &[][..]),
            (longest.as_str(), &[][..]),
            (alike.as_str(), &[][..]),
            (short.as_str(), &[SWATCH_NAMES_SHORTENED][..]),
            (accents.as_str(), &[SWATCH_NAMES_SHORTENED][..]),
        ] {
            let (mut kept, mut apart) = (Names::default(), Names::default());
            for name in [&long, &accented, &alike] {
                apart.swatch_bytes(name.as_bytes());
            }
            kept.absorb_among(apart, &[used], &[]);
            assert_eq!(kept.notes(), notes, "{}", used.len());
        }
    }

    /// A gradient's or pattern's name is shortened as a swatch name, the part before its newline and
    /// what follows it each by itself. Only a shortened shown name leaves a note, and one that isn't
    /// known to be in use leaves none.
    #[test]
    fn long_gradient_and_pattern_names_are_shortened_around_their_newline() {
        let (longest, long) = ("x".repeat(MAX_SWATCH_NAME), "x".repeat(MAX_SWATCH_NAME + 1));
        let short = short_swatch_name(&long).unwrap();
        for (name, want, noted) in [
            ("Sky\n1".to_string(), "Sky\n1".to_string(), false),
            (longest.clone(), longest.clone(), false),
            (format!("{longest}\n1"), format!("{longest}\n1"), false),
            (long.clone(), short.clone(), true),
            (format!("{long}\n1"), format!("{short}\n1"), true),
            (format!("Sky\n{long}"), format!("Sky\n{short}"), false),
            (format!("{long}\n{long}"), format!("{short}\n{short}"), true),
        ] {
            let mut names = Names::default();
            let read = names.paint_bytes(name.as_bytes(), ReadAs::GRADIENT);
            assert_eq!(paint_text(&read), want);
            assert_eq!(paint_shown(&read), (want.split('\n').next().unwrap(), noted));
            assert_eq!(names.paint(&V::Name(name.clone()), ReadAs::GRADIENT).as_deref(), Some(read.as_str()));
            // Read again, it stays as it is, without a note.
            let mut again = Names::default();
            assert_eq!(again.paint_bytes(want.as_bytes(), ReadAs::GRADIENT), want);
            assert!(again.notes().is_empty());
            let notes: Vec<&str> = noted.then_some(SWATCH_NAMES_SHORTENED).into_iter().collect();
            assert_eq!(names.notes(), notes);
            let mut kept = Names::default();
            kept.absorb_among(names, &[paint_shown(&read).0], &[(ReadAs::GRADIENT, &read)]);
            assert!(kept.notes().is_empty());
        }
    }

    /// A gradient's or pattern's name that is the text another one is shortened to reads as a different
    /// name, before the newline and after it, also where the cut falls inside a character.
    #[test]
    fn a_shortened_paint_name_is_no_other_name() {
        // Names of 1 to 4 bytes a character, each a character past the limit.
        for long in ["x", "é", "€", "🙂"].map(|c| c.repeat(MAX_SWATCH_NAME / c.len() + 1)) {
            let short = short_swatch_name(&long).unwrap();
            for (long, short) in
                [(long.clone(), short.clone()), (format!("{long}\n1"), format!("{short}\n1")), (format!("Sky\n{long}"), format!("Sky\n{short}"))]
            {
                let mut names = Names::default();
                let [cut, own] = [&long, &short].map(|name| names.paint_bytes(name.as_bytes(), ReadAs::GRADIENT));
                assert_ne!(cut, own);
                assert_eq!((own.as_str(), paint_text(&cut).as_str()), (short.as_str(), short.as_str()));
                assert!(!paint_shown_whole(&cut));
            }
        }
        // A name that ends as a shortened part does is still its own.
        for name in ["Rough cut".to_string(), format!("{}{CUT}", "x".repeat(MAX_SWATCH_NAME - CUT.len()))] {
            assert_eq!((paint_shown(&name), paint_text(&name)), ((name.as_str(), false), name.clone()));
            assert!(paint_shown_whole(&name));
        }
    }

    /// A number after a long name takes the place of the name's end, cut between characters.
    #[test]
    fn a_numbered_name_stays_within_the_limit() {
        assert_eq!(numbered_name("Sky", 2), "Sky 2");
        for (base, kept) in
            [("x".repeat(1003), 1003), ("x".repeat(1004), 1003), ("x".repeat(MAX_SWATCH_NAME), 1003), ("é".repeat(MAX_SWATCH_NAME / 2), 1002)]
        {
            for number in [2, 10, usize::MAX] {
                let name = numbered_name(&base, number);
                assert_eq!(name, format!("{} {number}", &base[..kept]));
                assert_eq!(short_swatch_name(&name), None);
            }
        }
    }

    /// The note on a long swatch name that isn't UTF-8 is on the shortened name, so it stays with the
    /// swatch when only the names in use keep theirs, one of the first names or a counted one.
    #[test]
    fn a_shortened_swatch_name_keeps_its_encoding_note() {
        let long = |i: usize| [&b"\xe9"[..], &b"x".repeat(MAX_SWATCH_NAME), i.to_string().as_bytes()].concat();
        let mut apart = Names::default();
        let short: Vec<String> = (0..=MAX_NAME_NOTES).map(|i| apart.swatch_bytes(&long(i))).collect();
        assert!(short.iter().all(|n| n.starts_with("éx") && n.len() == MAX_SWATCH_NAME));
        let mut kept = Names::default();
        kept.absorb_among(apart, &[&short[0], &short[MAX_NAME_NOTES]], &[]);
        assert_eq!(kept.noted, [NameNote { name: short[0].clone(), replaced: false, read_as: ReadAs::OTHER }]);
        assert_eq!(kept.more, [(hash(&short[MAX_NAME_NOTES]), ReadAs::OTHER)].into());
        assert_eq!(kept.notes().len(), 3, "the first name, the count and the shortening");
    }

    /// The note on a gradient's or pattern's name stays only where that is in use, not where an object
    /// has the same text for a name, and the other way around: for a short name and for one read as the
    /// text of a shortened name with its mark, among the first names or the counted ones.
    #[test]
    fn an_object_and_a_gradient_of_one_name_keep_their_own_notes() {
        let long = [&b"\xe9"[..], &b"x".repeat(MAX_SWATCH_NAME)].concat();
        let marked = Names::default().paint_bytes(&long, ReadAs::GRADIENT);
        let ordinary = [&b"\xe9"[..], &marked.as_bytes()[2..]].concat();
        for (paint, object) in [(&b"\xe9Sky"[..], &b"\xe9Sky"[..]), (&long[..], &ordinary[..])] {
            for before in [0, MAX_NAME_NOTES] {
                let read = |as_paint: bool, as_object: bool| {
                    let mut apart = Names::default();
                    for i in 0..before {
                        apart.bytes(&[&b"\xe9"[..], i.to_string().as_bytes()].concat());
                    }
                    let name = Names::default().paint_bytes(paint, ReadAs::GRADIENT);
                    if as_paint {
                        assert_eq!(apart.paint_bytes(paint, ReadAs::GRADIENT), name);
                    }
                    if as_object {
                        assert_eq!(apart.bytes(object), name);
                    }
                    (apart, name)
                };
                let kept = |as_paint: bool, as_object: bool, used: bool, painted: bool| {
                    let (apart, name) = read(as_paint, as_object);
                    let (objects, gradients) = ([name.as_str()], [(ReadAs::GRADIENT, name.as_str())]);
                    let mut kept = Names::default();
                    kept.absorb_among(apart, if used { &objects } else { &[] }, if painted { &gradients } else { &[] });
                    kept.noted.len() + kept.more.len()
                };
                let case = format!("{} bytes after {before} others", paint.len());
                assert_eq!(kept(true, false, true, false), 0, "a gradient that isn't used, {case}");
                assert_eq!(kept(false, true, false, true), 0, "an object that isn't used, {case}");
                assert_eq!(kept(true, false, false, true), 1, "a gradient, {case}");
                assert_eq!(kept(false, true, true, false), 1, "an object, {case}");
                // Both of a short name are one note, and only a shortened one is shown as another text.
                let both = if paint == object { 1 } else { 2 };
                assert_eq!(kept(true, true, true, true), both, "both, {case}");
                assert_eq!(kept(true, true, true, false), 1, "both read, {case}");
            }
        }
    }

    /// The note on the name of a gradient, a pattern or a palette's swatch of one stays only where that
    /// name is in use as the same, for a short name and a shortened one, one of the first or a counted one.
    #[test]
    fn a_paint_names_note_stays_for_its_own_kind_only() {
        let kinds = [ReadAs::GRADIENT, ReadAs::PATTERN, ReadAs::LABEL];
        for bytes in [b"\xe9Sky".to_vec(), [&b"\xe9"[..], &b"x".repeat(MAX_SWATCH_NAME)].concat()] {
            for before in [0, MAX_NAME_NOTES] {
                for (read, used) in kinds.iter().flat_map(|read| kinds.map(|used| (*read, used))) {
                    let (mut kept, mut apart) = (Names::default(), Names::default());
                    for i in 0..before {
                        apart.bytes(&[&b"\xe9"[..], i.to_string().as_bytes()].concat());
                    }
                    let name = apart.paint_bytes(&bytes, read);
                    kept.absorb_among(apart, &[], &[(used, &name)]);
                    let stays = usize::from(read == used);
                    assert_eq!(kept.noted.len() + kept.more.len(), stays, "{read:?} {used:?}, {} bytes after {before} others", bytes.len());
                }
            }
        }
    }

    /// The note that a palette swatch's own name was shortened doesn't stay for an object whose name is
    /// the text it was read as.
    #[test]
    fn a_kept_paint_names_shortening_is_not_an_objects() {
        let marked = Names::default().paint_bytes("x".repeat(MAX_SWATCH_NAME + 1).as_bytes(), ReadAs::LABEL);
        let (objects, labels) = ([marked.as_str()], [(ReadAs::LABEL, marked.as_str())]);
        for (used, paints, notes) in [(&objects[..], &[][..], &[][..]), (&[][..], &labels[..], &[SWATCH_NAMES_SHORTENED][..])] {
            let (mut kept, mut apart) = (Names::default(), Names::default());
            apart.keep_shortened(Shortened::default(), [marked.as_str()].into_iter());
            kept.absorb_among(apart, used, paints);
            assert_eq!(kept.notes(), notes);
        }
    }

    /// Encoding notes quote an ordinary name verbatim and omit the shortening mark from a paint name.
    #[test]
    fn encoding_notes_keep_an_ordinary_names_cut_suffix() {
        let mut names = Names::default();
        let long = [&b"\xe9"[..], &b"x".repeat(MAX_SWATCH_NAME)].concat();
        let short = short_swatch_name(&names.quiet(&long)).unwrap();
        let ordinary = format!("{short}{CUT}");
        let bytes = [&b"\xe9"[..], &ordinary.as_bytes()[2..]].concat();
        assert_eq!(names.bytes(&bytes), ordinary);
        assert_eq!(names.paint_bytes(&long, ReadAs::GRADIENT), ordinary);
        let notes = names.notes();
        assert!(notes[0].contains(&format!("`{ordinary}`")), "{notes:?}");
        assert!(notes[1].contains(&format!("`{short}`")), "{notes:?}");
    }

    /// Bytes the encoding doesn't define come in as U+FFFD, and the note says so.
    #[test]
    fn malformed_names_keep_a_replacement_character() {
        let mut names = Names::new(NameEncoding::Korean);
        let name = names.bytes(b"\xb7\xb9\xc0 1");
        assert!(name.contains('\u{fffd}'), "{name:?}");
        assert!(name.starts_with('레'), "{name:?}");
        let notes = names.notes();
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("isn't UTF-8, and parts of it aren't valid windows-949 either:"), "{notes:?}");
    }

    /// The notes name the first names once each, and count the others.
    #[test]
    fn name_notes_are_capped() {
        let mut names = Names::new(NameEncoding::Macintosh);
        for i in 0..10u8 {
            let bytes = [b'a' + i, 0x8e];
            names.bytes(&bytes);
            names.bytes(&bytes);
        }
        let notes = names.notes();
        assert_eq!(notes.len(), MAX_NAME_NOTES + 1);
        assert!(notes[0].contains("`aé`"), "{notes:?}");
        assert_eq!(notes.last().map(String::as_str), Some("more names that aren't UTF-8 were read as macintosh (7)"));
        let mut all = Names::new(NameEncoding::Macintosh);
        all.absorb(names);
        assert_eq!(all.notes(), notes);
        // The count stops at its limit, whatever the file holds.
        let mut many = Names::new(NameEncoding::Macintosh);
        for i in 0..MAX_NAME_NOTES + MAX_NAMES_COUNTED + 50 {
            let mut bytes = i.to_string().into_bytes();
            bytes.push(0x8e);
            many.bytes(&bytes);
        }
        assert_eq!(many.notes().last().map(String::as_str), Some("more names that aren't UTF-8 were read as macintosh (10000)"));
    }
}
