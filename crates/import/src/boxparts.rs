//! The parts of a file made of boxes (JPEG XL, JPEG 2000, HEIF and AVIF) that its decoder needs, read
//! from the shared [`Source`]. The boxes are found by their headers alone, so what the decoder passes
//! over is never read: video, other pictures, thumbnails, XML and padding.
//!
//! The JPEG 2000, HEIF and AVIF decoders take one buffer. [`jpeg2000`] and [`primary_image`] make a
//! smaller file for them, of the boxes and the item data they use in the order of the file, with the
//! sizes of the boxes and the places of the items (`iloc`) written for it. A box that runs past the end
//! of the file still does, so the decoder refuses the same files.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::ops::Range;

use vectorcraft_doc::source::{Source, SourceError};

/// The limit on boxes, items, extents, references and properties before reading the file whole. Also the
/// most boxes without image data that are passed in a JPEG XL container ([`super::jxlread::PixelParts`]).
pub(super) const MAX_ENTRIES: usize = 1 << 16;

/// A box, as its header places it in the file.
#[derive(Clone, Copy, Debug)]
pub(super) struct BoxAt {
    /// Its type.
    pub(super) kind: [u8; 4],
    /// Where its header starts.
    pub(super) start: u64,
    /// Where its data starts.
    pub(super) data: u64,
    /// Where it says it ends, which can be past the end of the file.
    pub(super) end: u64,
    /// It gives no size: it goes on to the end of the file.
    open: bool,
}

impl BoxAt {
    /// The box at `at`. `None` when no whole header is there, or the box is smaller than its header.
    pub(super) fn read(source: Source<'_>, at: u64) -> Result<Option<Self>, SourceError> {
        let left = source.len().saturating_sub(at);
        let mut header = [0; 16];
        let Some(out) = header.get_mut(..Self::header_len(left)).filter(|out| !out.is_empty()) else { return Ok(None) };
        match usize::try_from(at).ok().and_then(|at| source.head().get(at..at.checked_add(out.len())?)) {
            Some(known) => out.copy_from_slice(known),
            None => source.reader(at).read_exact(out)?,
        }
        Ok(Self::parse(at, left, out))
    }

    /// The number of bytes to read for a header, or zero when fewer than eight remain.
    pub(super) fn header_len(left: u64) -> usize {
        match left {
            0..8 => 0,
            8..16 => 8,
            _ => 16,
        }
    }

    /// Parses the header at `at`, with `left` bytes remaining in the file.
    pub(super) fn parse(at: u64, left: u64, header: &[u8]) -> Option<Self> {
        let &[s0, s1, s2, s3, k0, k1, k2, k3] = header.first_chunk()?;
        let short = u32::from_be_bytes([s0, s1, s2, s3]);
        let (size, head) = match short {
            0 => (left, 8),
            1 => (u64::from_be_bytes(*header.get(8..)?.first_chunk()?), 16),
            size => (u64::from(size), 8),
        };
        (size >= head).then_some(Self {
            kind: [k0, k1, k2, k3],
            start: at,
            data: at.saturating_add(head),
            end: at.saturating_add(size),
            open: short == 0,
        })
    }
}

/// Gives `found` the boxes beside each other from `from` on, until it answers `false`, a box isn't
/// readable, or the file ends → where the first bytes that are not in a box start.
pub(super) fn each_box(source: Source<'_>, from: u64, mut found: impl FnMut(BoxAt) -> bool) -> Result<u64, SourceError> {
    let mut at = from;
    while let Some(b) = BoxAt::read(source, at)? {
        at = b.end;
        if !found(b) {
            break;
        }
    }
    Ok(at.min(source.len()))
}

/// The parts of a file that its decoder gets.
#[derive(Default)]
struct Parts {
    /// Where they are.
    kept: Vec<Range<u64>>,
    /// The boxes whose size counts what they keep.
    boxes: Vec<BoxAt>,
}

impl Parts {
    /// All of `b`.
    fn whole(&mut self, b: BoxAt) {
        self.kept.push(b.start..b.end);
        self.boxes.push(b);
    }

    /// The header of `b`, with the extended type of a `uuid` box.
    fn header(&mut self, b: BoxAt) {
        let head = b.data.saturating_add(if &b.kind == b"uuid" { 16 } else { 0 });
        self.kept.push(b.start..head.min(b.end));
        self.boxes.push(b);
    }

    /// What starts at `at` and is not a box, which ends the file for a decoder.
    fn stop(&mut self, at: u64) {
        self.kept.push(at..at.saturating_add(16));
    }

    /// The smaller file of these parts of `source`, and where its bytes come from. `known` has bytes that
    /// were read already, all of them in these parts, and where they are.
    fn read(self, source: Source<'_>, (known_at, known): (u64, &[u8])) -> Result<(Vec<u8>, Layout), SourceError> {
        let layout = Layout::new(self.kept, source.len());
        let total = usize::try_from(layout.total).map_err(|_| SourceError::Memory)?;
        let mut file = Vec::new();
        file.try_reserve_exact(total).map_err(|_| SourceError::Memory)?;
        file.resize(total, 0);
        let mut rest = file.as_mut_slice();
        for range in &layout.kept {
            let len = usize::try_from(range.end - range.start).map_err(|_| SourceError::Memory)?;
            let (part, after) = rest.split_at_mut(len);
            rest = after;
            let into = known_at.checked_sub(range.start).filter(|_| known_at < range.end).and_then(|into| usize::try_from(into).ok());
            match into.and_then(|into| part.split_at_mut_checked(into)) {
                Some((before, part)) if part.len() >= known.len() => {
                    let (place, after) = part.split_at_mut(known.len());
                    source.reader(range.start).read_exact(before)?;
                    place.copy_from_slice(known);
                    source.reader(known_at + known.len() as u64).read_exact(after)?;
                }
                _ => source.reader(range.start).read_exact(part)?,
            }
        }
        for b in self.boxes.iter().filter(|b| !b.open) {
            let at = layout.moved(b.start);
            let size = layout.moved(b.end) - at;
            // A size of 64 bits follows the type.
            let (at, width) = if b.data - b.start == 16 { (at + 8, 8) } else { (at, 4) };
            put(&mut file, at, width, size);
        }
        Ok((file, layout))
    }
}

/// Where the parts of a file are, and where they go in the smaller file made of them.
struct Layout {
    /// In order and apart from each other.
    kept: Vec<Range<u64>>,
    /// Where each goes.
    to: Vec<u64>,
    /// The size of the smaller file.
    total: u64,
    /// The size of the file.
    len: u64,
}

impl Layout {
    fn new(mut parts: Vec<Range<u64>>, len: u64) -> Self {
        parts.sort_unstable_by_key(|part| part.start);
        let mut kept = Vec::<Range<u64>>::new();
        for part in parts {
            let part = part.start..part.end.min(len);
            match kept.last_mut() {
                _ if part.is_empty() => {}
                Some(last) if part.start <= last.end => last.end = last.end.max(part.end),
                _ => kept.push(part),
            }
        }
        let mut total = 0;
        let to = kept
            .iter()
            .map(|part| {
                let to = total;
                total += part.end - part.start;
                to
            })
            .collect();
        Self { kept, to, total, len }
    }

    /// Where offset `at` of the file is in the smaller file: as many bytes further on as are kept
    /// before it, or, past the end of the file, as far past the end of the smaller one. Two offsets
    /// never get further from each other, so a moved offset fits the field that held the offset.
    fn moved(&self, at: u64) -> u64 {
        if at >= self.len {
            return at - (self.len - self.total);
        }
        let before = self.kept.partition_point(|part| part.start <= at);
        let part = before.checked_sub(1).and_then(|i| self.kept.get(i).zip(self.to.get(i)));
        part.map_or(0, |(part, to)| to + (at.min(part.end) - part.start))
    }

    /// Whether some of `b` is kept.
    fn holds_some_of(&self, b: &BoxAt) -> bool {
        self.kept.get(self.kept.partition_point(|part| part.end <= b.start)).is_some_and(|part| part.start < b.end)
    }
}

/// Writes `value` as the big-endian number of `width` bytes at `at`.
fn put(file: &mut [u8], at: u64, width: usize, value: u64) {
    let field = usize::try_from(at).ok().and_then(|at| file.get_mut(at..at.checked_add(width)?));
    let bytes = value.to_be_bytes();
    if let Some((field, bytes)) = field.zip(bytes.len().checked_sub(width).and_then(|from| bytes.get(from..))) {
        field.copy_from_slice(bytes);
    }
}

/// The JP2 or JPX file `source` with the boxes its decoder uses: the signature, the file type, the
/// header, the associations and the first codestream. It keeps headers of extra boxes before `ftyp`
/// and of boxes the decoder refuses, such as a second codestream. `None` for a bare codestream or too
/// many boxes.
pub(super) fn jpeg2000(source: Source<'_>) -> Result<Option<Vec<u8>>, SourceError> {
    if source.head().starts_with(b"\xff\x4f") {
        return Ok(None);
    }
    let mut parts = Parts::default();
    let mut file_type = false;
    let mut codestream = false;
    let mut count = 0;
    let stopped = each_box(source, 0, |b| {
        count += 1;
        if count == MAX_ENTRIES {
            return false;
        }
        match &b.kind {
            b"ftyp" => {
                file_type = true;
                parts.whole(b);
            }
            b"jP  " => parts.whole(b),
            _ if !file_type => parts.header(b),
            b"jp2h" | b"asoc" => parts.whole(b),
            b"jp2c" if !codestream => {
                codestream = true;
                parts.whole(b);
            }
            b"jp2c" | b"jpch" | b"jplh" | b"comp" | b"ftbl" => parts.header(b),
            _ if b.end > source.len() => parts.header(b),
            _ => {}
        }
        true
    })?;
    if count == MAX_ENTRIES {
        return Ok(None);
    }
    parts.stop(stopped);
    Ok(Some(parts.read(source, (0, &[]))?.0))
}

/// The HEIF or AVIF file `source` with what its decoder uses of it: the file type, the tables of the
/// items (`meta`), and the data of the primary image and of the items [`Items::needed`] with it. `None` when the
/// tables can't be read here, or an item takes its data from another item: the whole file then tells.
pub(super) fn primary_image(source: Source<'_>) -> Result<Option<Vec<u8>>, SourceError> {
    let mut top = vec![];
    let mut short_uuid = false;
    let stopped = each_box(source, 0, |b| {
        short_uuid = &b.kind == b"uuid" && b.end.min(source.len()).saturating_sub(b.data) < 16;
        top.push(b);
        !short_uuid && top.len() < MAX_ENTRIES
    })?;
    if short_uuid || top.len() == MAX_ENTRIES {
        return Ok(None);
    }
    let mut parts = Parts::default();
    let mut places = vec![];
    let mut tables = vec![];
    // The first `meta` box counts.
    let meta = top.iter().find(|b| &b.kind == b"meta").copied();
    if let Some(meta) = meta {
        let Some(bytes) = source.read_at(meta.start, meta.end.min(source.len()) - meta.start)? else { return Ok(None) };
        let Some(items) = Items::read(&bytes, meta.data - meta.start)? else { return Ok(None) };
        let Some(data) = items.data(source.len()) else { return Ok(None) };
        parts.kept = data;
        places = items.places;
        tables = bytes;
    }
    let data = Layout::new(parts.kept.clone(), source.len());
    for b in top {
        let first_meta = meta.is_some_and(|meta| meta.start == b.start);
        if &b.kind == b"ftyp" || first_meta {
            parts.whole(b);
        } else if data.holds_some_of(&b) || &b.kind == b"moov" || b.end > source.len() {
            // The decoder tells an image sequence by its `moov` box.
            parts.header(b);
        }
    }
    parts.stop(stopped);
    let (mut file, layout) = parts.read(source, (meta.map_or(0, |meta| meta.start), &tables))?;
    let meta = meta.map_or(0, |meta| layout.moved(meta.start));
    for place in places.iter().filter(|place| place.method == FROM_FILE) {
        let base = layout.moved(place.base.value);
        put(&mut file, meta + place.base.at, place.base.width, base);
        for (offset, _) in &place.extents {
            put(&mut file, meta + offset.at, offset.width, layout.moved(place.base.value.saturating_add(offset.value)) - base);
        }
    }
    Ok(Some(file))
}

/// The construction method of an item whose data is at offsets in the file, ISO/IEC 14496-12.
const FROM_FILE: u64 = 0;
/// That of an item whose data is in the `idat` box of its `meta` box.
const FROM_IDAT: u64 = 1;

/// A number in a `meta` box, and where it is, counted from the start of the box.
#[derive(Clone, Copy)]
struct Field {
    at: u64,
    width: usize,
    value: u64,
}

/// An entry of an `iloc` box: where the data of an item is.
struct Place {
    item: u32,
    method: u64,
    base: Field,
    /// The offset from `base` and the length of each piece. A length of 0 goes on to the end of the file.
    extents: Vec<(Field, u64)>,
}

/// Reads big-endian numbers one after another.
struct Fields<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Fields<'a> {
    /// The numbers in the data of box `b` of `bytes`.
    fn of(bytes: &'a [u8], b: &BoxAt) -> Option<Self> {
        Some(Self { bytes: bytes.get(..usize::try_from(b.end).ok()?)?, at: usize::try_from(b.data).ok()? })
    }

    fn field(&mut self, width: usize) -> Option<Field> {
        let end = self.at.checked_add(width)?;
        let value = self.bytes.get(self.at..end)?.iter().fold(0, |v, b| v << 8 | u64::from(*b));
        let at = std::mem::replace(&mut self.at, end) as u64;
        Some(Field { at, width, value })
    }

    fn number(&mut self, width: usize) -> Option<u64> {
        Some(self.field(width)?.value)
    }

    /// An item id, 32 bits in the `wide` form and 16 otherwise.
    fn id(&mut self, wide: bool) -> Option<u32> {
        u32::try_from(self.number(if wide { 4 } else { 2 })?).ok()
    }

    /// The version of a full box, past its flags.
    fn version(&mut self) -> Option<u64> {
        Some(self.number(4)? >> 24)
    }

    /// Whether the `auxC` name identifies an alpha image.
    fn names_alpha(&self) -> Option<bool> {
        // The name comes after the version and flags, and ends with a zero.
        let bytes = self.bytes.get(self.at.saturating_add(4)..)?;
        let end = bytes.iter().position(|b| *b == 0)?;
        let name = bytes.get(..end).filter(|name| !name.is_empty())?;
        Some(name.ends_with(b"auxiliary:alpha") || name == b"urn:mpeg:hevc:2015:auxid:1")
    }
}

/// The items of a `meta` box.
#[derive(Default)]
struct Items {
    primary: Option<u32>,
    places: Vec<Place>,
    /// The extents in `places`.
    extents: usize,
    /// For an item, those that it is made of or that describe it.
    with: BTreeMap<u32, Vec<u32>>,
    /// For an item, its auxiliary images.
    auxiliary: BTreeMap<u32, Vec<u32>>,
    /// The references read.
    references: usize,
    /// Whether each `auxC` property could name alpha. Other properties are `None`.
    auxiliary_alpha: Vec<Option<bool>>,
    /// The properties of an item, counted from 1.
    properties: Vec<(u32, usize)>,
}

impl Items {
    /// The items of the `meta` box `bytes`, whose data starts at `data`. `None` when a table is cut
    /// short, repeated, or larger than [`MAX_ENTRIES`] allows, or `iloc` has an unsupported version.
    fn read(bytes: &[u8], data: u64) -> Result<Option<Self>, SourceError> {
        let mut items = Self::default();
        let mut read = Some(());
        let mut seen = BTreeSet::new();
        // The version and flags of the box come before the boxes in it.
        each_box(Source::Borrowed(bytes), data.saturating_add(4), |b| {
            let read_table = match &b.kind {
                b"pitm" => Self::read_primary,
                b"iloc" => Self::read_places,
                b"iref" => Self::read_references,
                b"iprp" => Self::read_properties,
                _ => return true,
            };
            // Decoders disagree on which table to use.
            read = seen.insert(b.kind).then(|| read_table(&mut items, bytes, &b)).flatten();
            read.is_some()
        })?;
        Ok(read.map(|()| items))
    }

    fn read_primary(&mut self, bytes: &[u8], b: &BoxAt) -> Option<()> {
        let mut fields = Fields::of(bytes, b)?;
        let wide = fields.version()? != 0;
        self.primary = Some(fields.id(wide)?);
        Some(())
    }

    fn read_places(&mut self, bytes: &[u8], b: &BoxAt) -> Option<()> {
        let mut fields = Fields::of(bytes, b)?;
        let version = fields.version().filter(|version| *version <= 2)?;
        let sizes = usize::try_from(fields.number(2)?).ok()?;
        let [offset, length, base, index] = [sizes >> 12, sizes >> 8 & 15, sizes >> 4 & 15, if version > 0 { sizes & 15 } else { 0 }];
        if offset.max(length).max(base).max(index) > 8 {
            return None;
        }
        for _ in 0..fields.number(if version < 2 { 2 } else { 4 })? {
            let item = fields.id(version == 2)?;
            let method = if version > 0 { fields.number(2)? & 15 } else { FROM_FILE };
            // The data reference.
            fields.number(2)?;
            let base = fields.field(base)?;
            let count = usize::try_from(fields.number(2)?).ok()?;
            self.extents += count;
            if self.extents > MAX_ENTRIES || self.places.len() >= MAX_ENTRIES {
                return None;
            }
            let extents = (0..count)
                .map(|_| {
                    fields.number(index)?;
                    Some((fields.field(offset)?, fields.number(length)?))
                })
                .collect::<Option<_>>()?;
            self.places.push(Place { item, method, base, extents });
        }
        Some(())
    }

    fn read_references(&mut self, bytes: &[u8], b: &BoxAt) -> Option<()> {
        let mut fields = Fields::of(bytes, b)?;
        let wide = fields.version()? != 0;
        let mut read = Some(());
        let inner = Source::Borrowed(fields.bytes);
        each_box(inner, fields.at as u64, |b| {
            read = self.read_reference(fields.bytes, &b, wide);
            read.is_some()
        })
        .ok()?;
        read
    }

    /// Notes which items a reference makes [`Self::needed`].
    fn read_reference(&mut self, bytes: &[u8], b: &BoxAt, wide: bool) -> Option<()> {
        let mut fields = Fields::of(bytes, b)?;
        let from = fields.id(wide)?;
        let count = fields.number(2)?;
        self.references += 1 + usize::try_from(count).ok()?;
        if self.references > MAX_ENTRIES {
            return None;
        }
        for _ in 0..count {
            let to = fields.id(wide)?;
            match &b.kind {
                b"thmb" => {}
                b"auxl" => self.auxiliary.entry(to).or_default().push(from),
                b"cdsc" => self.with.entry(to).or_default().push(from),
                _ => self.with.entry(from).or_default().push(to),
            }
        }
        Some(())
    }

    /// Reads item properties and their associations.
    fn read_properties(&mut self, bytes: &[u8], b: &BoxAt) -> Option<()> {
        let mut read = Some(());
        let mut seen_list = false;
        let inner = Source::Borrowed(bytes.get(..usize::try_from(b.end).ok()?)?);
        each_box(inner, b.data, |b| {
            read = match &b.kind {
                b"ipco" if !std::mem::replace(&mut seen_list, true) => self.read_property_list(bytes, &b),
                b"ipco" => None,
                b"ipma" => self.read_associations(bytes, &b),
                _ => Some(()),
            };
            read.is_some()
        })
        .ok()?;
        read
    }

    fn read_property_list(&mut self, bytes: &[u8], b: &BoxAt) -> Option<()> {
        let fields = Fields::of(bytes, b)?;
        each_box(Source::Borrowed(fields.bytes), b.data, |b| {
            let alpha = (&b.kind == b"auxC").then(|| Fields::of(bytes, &b).and_then(|fields| fields.names_alpha()).unwrap_or(true));
            self.auxiliary_alpha.push(alpha);
            self.auxiliary_alpha.len() < MAX_ENTRIES
        })
        .ok()?;
        (self.auxiliary_alpha.len() < MAX_ENTRIES).then_some(())
    }

    fn read_associations(&mut self, bytes: &[u8], b: &BoxAt) -> Option<()> {
        let mut fields = Fields::of(bytes, b)?;
        let version_and_flags = fields.number(4)?;
        let (wide, large) = (version_and_flags >> 24 != 0, version_and_flags & 1 == 1);
        for _ in 0..fields.number(4)? {
            let item = fields.id(wide)?;
            let count = usize::try_from(fields.number(1)?).ok()?;
            if self.properties.len() + count > MAX_ENTRIES {
                return None;
            }
            for _ in 0..count {
                // The highest bit says that the property is essential.
                let property = if large { fields.number(2)? & 0x7fff } else { fields.number(1)? & 0x7f };
                self.properties.push((item, usize::try_from(property).ok()?));
            }
        }
        Some(())
    }

    /// The items whose `auxC` properties all rule out alpha.
    fn other_auxiliary(&self) -> BTreeSet<u32> {
        let mut alpha_by_item = BTreeMap::new();
        for &(item, property) in &self.properties {
            if let Some(&Some(alpha)) = property.checked_sub(1).and_then(|at| self.auxiliary_alpha.get(at)) {
                alpha_by_item.entry(item).and_modify(|any_alpha| *any_alpha |= alpha).or_insert(alpha);
            }
        }
        alpha_by_item.into_iter().filter_map(|(item, alpha)| (!alpha).then_some(item)).collect()
    }

    /// The primary image and the items that go with it: those it is made of (the tiles of a grid) and
    /// those that belong to it (an alpha image, EXIF data). A thumbnail, a depth map and another picture
    /// are not needed.
    fn needed(&self, primary: u32) -> BTreeSet<u32> {
        let other = self.other_auxiliary();
        let mut needed = BTreeSet::from([primary]);
        let mut next = vec![primary];
        while let Some(item) = next.pop() {
            let auxiliary = self.auxiliary.get(&item).into_iter().flatten().filter(|item| !other.contains(item));
            next.extend(self.with.get(&item).into_iter().flatten().chain(auxiliary).filter(|item| needed.insert(**item)));
        }
        needed
    }

    /// File extents of the items [`Self::needed`]. `None` without a primary item, for unsupported
    /// construction methods or offset overflow, or if one item's file extents overlap.
    fn data(&self, len: u64) -> Option<Vec<Range<u64>>> {
        let needed = self.needed(self.primary?);
        let mut data = vec![];
        for place in self.places.iter().filter(|place| needed.contains(&place.item)) {
            match place.method {
                FROM_FILE => {}
                FROM_IDAT => continue,
                _ => return None,
            }
            for (offset, length) in &place.extents {
                let start = place.base.value.checked_add(offset.value)?;
                let end = if *length == 0 { len } else { start.saturating_add(*length) };
                if start < end {
                    data.push((place.item, start..end));
                }
            }
        }
        // Packing keeps shared bytes once, but the decoder counts each extent.
        data.sort_unstable_by_key(|(item, range)| (*item, range.start));
        if data.windows(2).any(|pair| pair[0].0 == pair[1].0 && pair[0].1.end > pair[1].1.start) {
            return None;
        }
        Some(data.into_iter().map(|(_, range)| range).collect())
    }
}
