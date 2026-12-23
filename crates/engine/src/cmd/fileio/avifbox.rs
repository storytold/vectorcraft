//! The boxes of an AVIF file that [`super::avifread`] reads itself (ISO/IEC 14496-12 and ISO/IEC
//! 23008-12): the primary item, the properties items have and the tiles a `grid` item lists. They
//! are read as craft-image-codecs's decoder reads them, so both find the same items.

use std::collections::BTreeMap;

use super::jp2read::boxes;

/// The boxes of an AVIF file's `meta` box.
pub(super) struct Container<'a> {
    #[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
    file: &'a [u8],
    #[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
    children: Vec<(&'a [u8], &'a [u8])>,
    properties: Vec<(&'a [u8], &'a [u8])>,
    /// The properties each item has, counted from 1.
    associations: BTreeMap<u32, Vec<usize>>,
    /// The `pitm` box's data.
    #[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
    pitm: &'a [u8],
    /// The primary item.
    pub(super) primary: u32,
}

/// Reads big-endian fields one after another.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn take(&mut self, n: usize) -> Option<u32> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head.iter().fold(0, |v, b| v << 8 | u32::from(*b)))
    }

    /// An item id, 32 bits in the `wide` form and 16 otherwise.
    fn id(&mut self, wide: bool) -> Option<u32> {
        self.take(if wide { 4 } else { 2 })
    }
}

impl<'a> Container<'a> {
    /// `None` when `file` has no `meta` box, no primary item or a cut-short property list.
    pub(super) fn read(file: &'a [u8]) -> Option<Self> {
        let (_, meta) = boxes(file).find(|(t, _)| *t == b"meta")?;
        // `meta` is a full box: its version and flags come before its children.
        let children: Vec<_> = boxes(meta.get(4..)?).collect();
        // The last `pitm` box counts.
        let pitm = children.iter().rfind(|(t, _)| *t == b"pitm")?.1;
        let mut fields = Fields(pitm);
        let version = fields.take(1)?;
        fields.take(3)?;
        let primary = fields.id(version != 0)?;
        let within =
            |kind: &'static [u8; 4]| children.iter().filter(|(t, _)| *t == b"iprp").flat_map(|(_, d)| boxes(d)).filter(move |(t, _)| *t == kind);
        let properties = within(b"ipco").flat_map(|(_, d)| boxes(d)).collect();
        let mut associations = BTreeMap::<u32, Vec<usize>>::new();
        for (_, ipma) in within(b"ipma") {
            let mut fields = Fields(ipma);
            let (version, flags) = (fields.take(1)?, fields.take(3)?);
            for _ in 0..fields.take(4)? {
                let item = associations.entry(fields.id(version != 0)?).or_default();
                for _ in 0..fields.take(1)? {
                    let index = if flags & 1 == 1 { fields.take(2)? & 0x7fff } else { fields.take(1)? & 0x7f };
                    item.push(index as usize);
                }
            }
        }
        Some(Self {
            #[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
            file,
            #[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
            children,
            properties,
            associations,
            #[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
            pitm,
            primary,
        })
    }

    /// The data of the `kind` properties `item` has, in order.
    pub(super) fn properties<'b>(&'b self, item: u32, kind: &'b [u8; 4]) -> impl Iterator<Item = &'a [u8]> + 'b {
        let indices = self.associations.get(&item).into_iter().flatten();
        // Index 0 means no property.
        indices.filter_map(move |i| self.properties.get(i.checked_sub(1)?)).filter(move |(t, _)| *t == kind).map(|(_, d)| *d)
    }
}

/// A reference between items.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
struct Reference<'a> {
    /// Its box's type, as it lies in the file.
    kind: &'a [u8],
    from: u32,
    to: Vec<u32>,
}

/// The items that make up the primary image.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
pub(super) struct Parts {
    /// The primary item, then its alpha image.
    pub(super) images: Vec<u32>,
    /// The tiles of each image that is a grid, one entry for each time the grid lists a tile.
    pub(super) grids: Vec<Vec<u32>>,
    /// The first tile of the primary item, when that is a grid.
    pub(super) tile: Option<u32>,
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
impl<'a> Container<'a> {
    /// The `auxC` types of an alpha image: the AV1 and the older HEVC spelling.
    const ALPHA: [&'static [u8]; 2] = [b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha", b"urn:mpeg:hevc:2015:auxid:1"];

    /// The most bytes of [`Self::tables`] the decoder may go through to look up the items that the
    /// image is made of. It reads the tables from the start for each tile a grid lists, however
    /// often it lists it, and for each auxiliary image. A color and an alpha grid of 4,096 tiles
    /// each, all of them items of their own with a few properties, take about 0.7 of this.
    const MAX_LOOKUP_BYTES: u64 = 1 << 32;

    fn children_of(&self, kind: &'static [u8; 4]) -> impl Iterator<Item = &'a [u8]> {
        self.children.iter().filter(move |(t, _)| *t == kind).map(|(_, d)| *d)
    }

    /// The `kind` references between items. `None` when one is cut short.
    fn references(&self, kind: &[u8; 4]) -> Option<Vec<Reference<'a>>> {
        let mut found = vec![];
        for iref in self.children_of(b"iref") {
            let wide = *iref.first()? != 0;
            for (kind, data) in boxes(iref.get(4..)?).filter(|(t, _)| *t == kind) {
                let mut fields = Fields(data);
                let (from, count) = (fields.id(wide)?, fields.take(2)?);
                found.push(Reference { kind, from, to: (0..count).map(|_| fields.id(wide)).collect::<Option<_>>()? });
            }
        }
        Some(found)
    }

    /// The type of each item; the first `infe` box of an item counts.
    fn types(&self) -> Option<BTreeMap<u32, &'a [u8]>> {
        let mut types = BTreeMap::new();
        for iinf in self.children_of(b"iinf") {
            let entries = iinf.get(if *iinf.first()? == 0 { 6 } else { 8 }..)?;
            for (_, infe) in boxes(entries).filter(|(t, _)| *t == b"infe") {
                // Version, flags, the id, then a 16-bit protection index before the type.
                let (id, kind) = match infe.first()? {
                    0 | 1 => continue,
                    2 => (Fields(infe.get(4..)?).id(false)?, infe.get(8..12)?),
                    _ => (Fields(infe.get(4..)?).id(true)?, infe.get(10..14)?),
                };
                types.entry(id).or_insert(kind);
            }
        }
        Some(types)
    }

    /// Whether the data of an `auxC` property names an alpha image: one of [`Self::ALPHA`], ended by
    /// a zero byte or the end of the box. Only that much of it is read, since an item can list one
    /// long property many times.
    fn names_alpha(auxc: &[u8]) -> bool {
        let ends = |rest: &[u8]| rest.first().is_none_or(|b| *b == 0);
        auxc.get(4..).is_some_and(|name| Self::ALPHA.iter().any(|alpha| name.strip_prefix(*alpha).is_some_and(ends)))
    }

    /// The bytes of the tables that say what the items are, where their data is and which properties
    /// they have.
    fn tables(&self) -> usize {
        let ipma = self.children_of(b"iprp").flat_map(boxes).filter(|(t, _)| *t == b"ipma").map(|(_, d)| d);
        self.children_of(b"iinf").chain(self.children_of(b"iloc")).chain(ipma).map(<[u8]>::len).sum()
    }

    /// What the primary image is made of. `None` when the items can't be read, or when looking them
    /// up would take the decoder too long ([`Self::MAX_LOOKUP_BYTES`]).
    pub(super) fn parts(&self) -> Option<Parts> {
        let types = self.types()?;
        let is_alpha =
            |item: u32| types.get(&item).is_some_and(|t| *t == b"av01" || *t == b"grid") && self.properties(item, b"auxC").any(Self::names_alpha);
        let auxiliary: Vec<_> = self.references(b"auxl")?.into_iter().filter(|r| r.to.contains(&self.primary)).map(|r| r.from).collect();
        let too_many = |lookups: usize| (lookups as u64).saturating_mul(self.tables() as u64) > Self::MAX_LOOKUP_BYTES;
        if too_many(auxiliary.len()) {
            return None;
        }
        // The first alpha image counts.
        let alpha = auxiliary.into_iter().find(|item| is_alpha(*item));
        let lists = self.references(b"dimg")?;
        let tiles = |grid: u32| -> Option<Vec<u32>> {
            types.get(&grid).filter(|t| **t == b"grid")?;
            Some(lists.iter().filter(|r| r.from == grid).flat_map(|r| r.to.iter().copied()).collect())
        };
        let color = tiles(self.primary);
        let tile = color.as_ref().and_then(|tiles| tiles.first().copied());
        let grids: Vec<_> = color.into_iter().chain(alpha.and_then(tiles)).collect();
        if too_many(grids.iter().map(Vec::len).sum()) {
            return None;
        }
        Some(Parts { images: std::iter::once(self.primary).chain(alpha).collect(), grids, tile })
    }

    /// Whether `item` is one of several layers in its AV1 data: it selects a layer (`lsel`) or an
    /// operating point (`a1op`), or says where the layers end (`a1lx`).
    pub(super) fn layered(&self, item: u32) -> bool {
        [b"lsel", b"a1op", b"a1lx"].into_iter().any(|kind| self.properties(item, kind).next().is_some())
    }

    /// The transfer characteristics (ITU-T H.273) that `item`'s first `nclx` box names.
    pub(super) fn transfer(&self, item: u32) -> Option<u32> {
        let nclx = self.properties(item, b"colr").find_map(|d| d.strip_prefix(b"nclx"))?;
        Fields(nclx.get(2..)?).take(2)
    }

    /// The first ICC profile `item` has.
    pub(super) fn icc(&self, item: u32) -> Option<&'a [u8]> {
        self.properties(item, b"colr").find_map(|d| d.strip_prefix(b"prof").or_else(|| d.strip_prefix(b"rICC")))
    }

    /// The width and height `item` declares (`ispe`).
    pub(super) fn size(&self, item: u32) -> Option<(u32, u32)> {
        let mut fields = Fields(self.properties(item, b"ispe").next()?);
        fields.take(4)?;
        Some((fields.take(4)?, fields.take(4)?))
    }

    /// The file with `tile` as its primary item and without alpha images, so that decoding it
    /// decodes that one picture. `None` when `tile` isn't a picture (a grid's tile can't be a grid)
    /// or when the `pitm` box has no room for its id.
    pub(super) fn only(&self, tile: u32) -> Option<Vec<u8>> {
        if *self.types()?.get(&tile)? != b"av01" {
            return None;
        }
        let mut file = self.file.to_vec();
        let mut write = |over: &[u8], at: usize, new: &[u8]| -> Option<()> {
            let start = over.as_ptr().addr().checked_sub(self.file.as_ptr().addr())?.checked_add(at)?;
            file.get_mut(start..start.checked_add(new.len())?)?.copy_from_slice(new);
            Some(())
        };
        if *self.pitm.first()? == 0 {
            write(self.pitm, 4, &u16::try_from(tile).ok()?.to_be_bytes())?;
        } else {
            write(self.pitm, 4, &tile.to_be_bytes())?;
        }
        for reference in self.references(b"auxl")? {
            write(reference.kind, 0, b"free")?;
        }
        Some(file)
    }
}
