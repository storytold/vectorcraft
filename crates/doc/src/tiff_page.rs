//! Which image of a TIFF or BigTIFF the file is shown as. The search reads the directories up to
//! that image and nothing after it, and copies no tag's values.

use std::collections::HashSet;

/// Most directories the search lists, those of the main chain and their SubIFDs together.
pub(crate) const MAX_DIRECTORIES: usize = 10_000;
/// Most entries a directory may have.
pub(crate) const MAX_ENTRIES: u64 = u16::MAX as u64;
/// How deep SubIFDs are followed.
const MAX_SUB_DEPTH: usize = 4;
/// Most SubIFDs followed for one directory.
pub(crate) const MAX_SUB_IFDS: u64 = 256;

/// The image of a TIFF that the file is shown as ([`shown_page`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShownPage {
    /// Its index among the pages [`craft_image_codecs::tiff_info`] lists: 0 for the first directory.
    pub(crate) page: usize,
    /// The offset of its directory.
    pub(crate) ifd: usize,
}

/// The image TIFF or BigTIFF `bytes` are shown as. Selects the first image in the main directory
/// chain that has a width and height and is neither a reduced copy nor a mask. Falls back to the
/// first directory's image when no image meets those conditions.
/// It is the page [`craft_image_codecs::TiffInfo::default_page`] gives, so the search follows the
/// same directories in the same order with the same limits. Reads only the directories up to that
/// page; `None` for other bytes and a first directory that can't be read.
pub(crate) fn shown_page(bytes: &[u8]) -> Option<ShownPage> {
    Search::new(bytes)?.shown()
}

/// [`shown_page`] when it is not the first directory, the one a decoder opens.
pub(crate) fn later_shown_page(bytes: &[u8]) -> Option<ShownPage> {
    shown_page(bytes).filter(|p| p.page > 0)
}

/// One entry of a directory: its field type, its number of values and where they are.
#[derive(Clone, Copy)]
struct Entry {
    ty: u16,
    count: u64,
    at: u64,
}

/// What the search needs of a directory.
struct Directory {
    /// Whether it holds an image with a size that is neither a reduced copy nor a mask.
    shown: bool,
    sub_ifds: Option<Entry>,
    /// The offset of the next directory in its chain, 0 at the end.
    next: u64,
}

struct Search<'a> {
    bytes: &'a [u8],
    le: bool,
    big: bool,
    /// The offset of the first directory.
    first: u64,
    seen: HashSet<u64>,
    /// How many directories have been listed.
    listed: usize,
    /// How many more entries may be read. Directories that don't overlap have no more than fit in
    /// the file.
    entries_left: u64,
}

impl<'a> Search<'a> {
    fn new(bytes: &'a [u8]) -> Option<Self> {
        let (le, big) = match bytes.get(..4)? {
            b"II*\0" => (true, false),
            b"MM\0*" => (false, false),
            b"II+\0" => (true, true),
            b"MM\0+" => (false, true),
            _ => return None,
        };
        let mut search = Search { bytes, le, big, first: 0, seen: HashSet::new(), listed: 0, entries_left: bytes.len() as u64 / 12 + 64 };
        // A BigTIFF's header says that its offsets take 8 bytes, then holds a zero.
        if big && (search.u16_at(4)? != 8 || search.u16_at(6)? != 0) {
            return None;
        }
        search.first = search.word(if big { 8 } else { 4 })?;
        Some(search)
    }

    fn shown(&mut self) -> Option<ShownPage> {
        let found = self.chain(self.first, 0);
        let first = || usize::try_from(self.first).ok().filter(|_| self.listed > 0).map(|ifd| ShownPage { page: 0, ifd });
        found.or_else(first)
    }

    /// Lists the directories of the chain that starts at `at`, each followed by its SubIFDs, up to
    /// the image shown. Only a directory of the main chain, at `depth` 0, can be that image.
    fn chain(&mut self, mut at: u64, depth: usize) -> Option<ShownPage> {
        while at != 0 {
            let page = self.listed;
            let directory = self.directory(at)?;
            self.listed += 1;
            if depth == 0 && directory.shown {
                return Some(ShownPage { page, ifd: usize::try_from(at).ok()? });
            }
            if let Some(subs) = directory.sub_ifds.filter(|_| depth < MAX_SUB_DEPTH) {
                for i in 0..subs.count.min(MAX_SUB_IFDS) {
                    let Some(sub) = self.uint(&subs, i) else { break };
                    self.chain(sub, depth + 1);
                }
            }
            at = directory.next;
        }
        None
    }

    /// The directory at `at`; `None` when it was listed before, isn't whole in the file or passes a
    /// limit, which ends its chain.
    fn directory(&mut self, at: u64) -> Option<Directory> {
        let header_len = if self.big { 16 } else { 8 };
        if self.listed >= MAX_DIRECTORIES || !self.seen.insert(at) || at < header_len {
            return None;
        }
        let (count, first, entry_len) =
            if self.big { (self.u64_at(at)?, at.checked_add(8)?, 20) } else { (u64::from(self.u16_at(at)?), at.checked_add(2)?, 12) };
        self.entries_left = self.entries_left.checked_sub(count)?;
        if count > MAX_ENTRIES {
            return None;
        }
        let next = self.word(first.checked_add(count * entry_len)?)?;
        // The first entry of each tag counts.
        let [mut new_kind, mut old_kind, mut width, mut height, mut sub_ifds] = [None::<Entry>; 5];
        for i in 0..count {
            let e = first + i * entry_len;
            let slot = match self.u16_at(e)? {
                254 => &mut new_kind,
                255 => &mut old_kind,
                256 => &mut width,
                257 => &mut height,
                330 => &mut sub_ifds,
                _ => continue,
            };
            if slot.is_none() {
                *slot = self.entry(e);
            }
        }
        let first_value = |entry: Option<Entry>| entry.and_then(|entry| self.uint(&entry, 0));
        let sized = |side| first_value(side).is_some_and(|v| (1..=u64::from(u32::MAX)).contains(&v));
        // NewSubfileType's bit 0 is a reduced copy and its bit 2 a mask; SubfileType 2 is a reduced
        // copy.
        let page = first_value(new_kind).unwrap_or(0) & 0b101 == 0 && first_value(old_kind) != Some(2);
        let sub_ifds = sub_ifds.filter(|subs| matches!(subs.ty, 4 | 13 | 16 | 18));
        Some(Directory { shown: page && sized(width) && sized(height), sub_ifds, next })
    }

    /// The entry at `e`; `None` for one of an unknown field type, which readers pass over. A SubIFDs
    /// entry (tag 330) is given with any type: one of an unknown type lists no SubIFDs, and no later
    /// entry replaces it.
    fn entry(&self, e: u64) -> Option<Entry> {
        let ty = self.u16_at(e + 2)?;
        let size = match type_size(ty) {
            Some(size) => size,
            None if self.u16_at(e)? == 330 => return Some(Entry { ty, count: 0, at: 0 }),
            None => return None,
        };
        let count = self.word(e + 4)?;
        let (value, inline) = if self.big { (e + 12, 8) } else { (e + 8, 4) };
        // Values that fit in the entry's last word are there; otherwise that word points to them.
        let fits = size.checked_mul(count).is_some_and(|len| len <= inline);
        Some(Entry { ty, count, at: if fits { value } else { self.word(value)? } })
    }

    /// Value `i` of an entry of BYTE, SHORT, LONG, IFD, LONG8 or IFD8 values.
    fn uint(&self, entry: &Entry, i: u64) -> Option<u64> {
        if i >= entry.count {
            return None;
        }
        let at = entry.at.checked_add(i.checked_mul(type_size(entry.ty)?)?)?;
        match entry.ty {
            1 => self.read::<1>(at).map(|[b]| u64::from(b)),
            3 => self.u16_at(at).map(u64::from),
            4 | 13 => self.u32_at(at).map(u64::from),
            16 | 18 => self.u64_at(at),
            _ => None,
        }
    }

    fn read<const N: usize>(&self, at: u64) -> Option<[u8; N]> {
        let at = usize::try_from(at).ok()?;
        self.bytes.get(at..at.checked_add(N)?)?.try_into().ok()
    }

    fn u16_at(&self, at: u64) -> Option<u16> {
        self.read(at).map(if self.le { u16::from_le_bytes } else { u16::from_be_bytes })
    }

    fn u32_at(&self, at: u64) -> Option<u32> {
        self.read(at).map(if self.le { u32::from_le_bytes } else { u32::from_be_bytes })
    }

    fn u64_at(&self, at: u64) -> Option<u64> {
        self.read(at).map(if self.le { u64::from_le_bytes } else { u64::from_be_bytes })
    }

    /// The offset or count at `at`: 8 bytes in a BigTIFF, otherwise 4.
    fn word(&self, at: u64) -> Option<u64> {
        if self.big { self.u64_at(at) } else { self.u32_at(at).map(u64::from) }
    }
}

/// The bytes one value of field type `ty` takes; `None` for unknown types.
pub(crate) fn type_size(ty: u16) -> Option<u64> {
    match ty {
        1 | 2 | 6 | 7 => Some(1),
        3 | 8 => Some(2),
        4 | 9 | 11 | 13 => Some(4),
        5 | 10 | 12 | 16..=18 => Some(8),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of a [`file`]: its tags of one LONG each, and the directories its SubIFDs entry
    /// and its next offset point to, by index.
    #[derive(Clone, Default)]
    struct Dir {
        tags: Vec<(u16, u32)>,
        sub: Option<usize>,
        next: Option<usize>,
    }

    impl Dir {
        /// An image of 2 × 1 pixels with NewSubfileType `kind`: 0 a page, 1 a reduced copy, 4 a mask.
        fn image(kind: u32) -> Self {
            Dir { tags: vec![(254, kind), (256, 2), (257, 1)], ..Dir::default() }
        }

        fn sub(self, sub: usize) -> Self {
            Dir { sub: Some(sub), ..self }
        }

        fn next(self, next: usize) -> Self {
            Dir { next: Some(next), ..self }
        }
    }

    /// The offset of directory `i` of a [`file`].
    fn offset(i: usize) -> usize {
        16 + 128 * i
    }

    /// A TIFF, or a BigTIFF when `big`, of `dirs` without pixels, little-endian when `le`.
    fn file(le: bool, big: bool, dirs: &[Dir]) -> Vec<u8> {
        let put = |f: &mut Vec<u8>, v: usize, n: usize| {
            let bytes = (v as u64).to_le_bytes();
            if le { f.extend(&bytes[..n]) } else { f.extend(bytes[..n].iter().rev()) }
        };
        let word = if big { 8 } else { 4 };
        let mut f = if le { b"II".to_vec() } else { b"MM".to_vec() };
        put(&mut f, if big { 43 } else { 42 }, 2);
        if big {
            put(&mut f, 8, 2);
            put(&mut f, 0, 2);
        }
        put(&mut f, offset(0), word);
        for (i, dir) in dirs.iter().enumerate() {
            f.resize(offset(i), 0);
            let sub = dir.sub.map(|sub| (330, offset(sub)));
            let entries: Vec<_> = dir.tags.iter().map(|&(tag, v)| (tag, v as usize)).chain(sub).collect();
            put(&mut f, entries.len(), if big { 8 } else { 2 });
            for (tag, value) in entries {
                put(&mut f, usize::from(tag), 2);
                put(&mut f, 4, 2);
                put(&mut f, 1, word);
                put(&mut f, value, 4);
                f.resize(f.len() + word - 4, 0);
            }
            put(&mut f, dir.next.map_or(0, offset), word);
        }
        f
    }

    /// The image shown is the page the pixels are decoded from, in TIFFs and BigTIFFs of both byte
    /// orders.
    #[test]
    fn the_image_shown_is_the_default_page_of_the_decoder() {
        let (page, copy, mask) = (Dir::image(0), Dir::image(1), Dir::image(4));
        let sizeless = Dir { tags: vec![(256, 2)], ..Dir::default() };
        let old_copy = Dir { tags: vec![(255, 2), (256, 2), (257, 1)], ..Dir::default() };
        // What the file holds, its directories, the page's index and its directory.
        let cases = [
            ("a page first", vec![page.clone().next(1), page.clone()], 0, 0),
            ("a reduced copy first", vec![copy.clone().next(1), page.clone()], 1, 1),
            ("a copy by the older tag", vec![old_copy.next(1), page.clone()], 1, 1),
            ("a mask and an image without a height first", vec![mask.clone().next(1), sizeless.next(2), page.clone()], 2, 2),
            ("a copy with a SubIFD first", vec![copy.clone().sub(2).next(1), page.clone(), copy.clone()], 2, 1),
            ("a page only as a SubIFD", vec![copy.clone().sub(1), page.clone()], 0, 0),
            ("a page that is also a SubIFD", vec![copy.clone().sub(1).next(1), page.clone()], 0, 0),
            ("a chain that returns to its start", vec![copy.clone().next(1), mask.next(0)], 0, 0),
            (
                "SubIFDs nested deeper than are followed",
                vec![copy.clone().sub(1).next(6), copy.clone().sub(2), copy.clone().sub(3), copy.clone().sub(4), copy.clone().sub(5), copy, page],
                5,
                6,
            ),
        ];
        for (what, dirs, page, dir) in cases {
            for (le, big) in [(true, false), (false, false), (true, true), (false, true)] {
                let file = file(le, big, &dirs);
                let want = ShownPage { page, ifd: offset(dir) };
                assert_eq!(shown_page(&file), Some(want), "{what}, little-endian {le}, BigTIFF {big}");
                let info = craft_image_codecs::tiff_info(&file).unwrap();
                let default = info.default_page().unwrap();
                assert_eq!((default, info.pages[default].ifd_offset), (page, offset(dir) as u64), "{what}: the decoder's page");
            }
        }
    }

    /// The directories after the image shown are not read.
    #[test]
    fn the_search_stops_at_the_image_shown() {
        let mut dirs = vec![Dir::image(1).next(1), Dir::image(0).next(2)];
        dirs.extend((3..50).map(|next| Dir::image(0).next(next)));
        dirs.push(Dir::image(0));
        let file = file(true, false, &dirs);
        assert_eq!(craft_image_codecs::tiff_info(&file).unwrap().pages.len(), 50);
        let mut search = Search::new(&file).unwrap();
        assert_eq!(search.shown(), Some(ShownPage { page: 1, ifd: offset(1) }));
        assert_eq!((search.listed, search.seen.len()), (2, 2));
    }

    /// Directories that share their bytes end the search once they have more entries than fit in the
    /// file, as does a chain of more directories than are listed.
    #[test]
    fn the_search_reads_no_more_directories_than_its_limits() {
        // Two directories of 200 entries of an unknown type, at 8 and 12, in 2,418 bytes.
        let mut shared = b"II*\0\x08\0\0\0".to_vec();
        shared.resize(2418, 0);
        for at in [8, 12] {
            shared[at] = 200;
        }
        shared[2410] = 12;
        let mut search = Search::new(&shared).unwrap();
        assert_eq!(search.shown(), Some(ShownPage { page: 0, ifd: 8 }));
        assert_eq!((search.listed, search.seen.len()), (1, 2));

        let mut long: Vec<_> = (1..=MAX_DIRECTORIES).map(|next| Dir::image(1).next(next)).collect();
        long.push(Dir::image(0));
        assert_eq!(shown_page(&file(true, false, &long)), Some(ShownPage { page: 0, ifd: offset(0) }));
        long.remove(0);
        // Without its first copy, every other directory is one place earlier.
        let long: Vec<_> = long.into_iter().map(|dir| Dir { next: dir.next.map(|next| next - 1), ..dir }).collect();
        let last = MAX_DIRECTORIES - 1;
        assert_eq!(shown_page(&file(true, false, &long)), Some(ShownPage { page: last, ifd: offset(last) }));
    }

    /// Other files, and a TIFF whose first directory isn't whole in the file, show no image.
    #[test]
    fn a_file_without_a_readable_first_directory_shows_no_image() {
        assert_eq!(shown_page(b"not an image"), None);
        assert_eq!(shown_page(b"II"), None);
        let file = file(true, false, &[Dir::image(0)]);
        assert_eq!(shown_page(&file), Some(ShownPage { page: 0, ifd: offset(0) }));
        assert_eq!(shown_page(&file[..file.len() - 1]), None);
    }
}
