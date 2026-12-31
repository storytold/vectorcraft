//! Which image of a TIFF or BigTIFF the file is shown as.

/// The image of a TIFF that the file is shown as ([`shown_page`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShownPage {
    /// Its index among the pages [`craft_image_codecs::tiff_info`] lists: 0 for the first directory.
    pub(crate) page: usize,
    /// The offset of its directory.
    pub(crate) ifd: usize,
}

/// The image TIFF or BigTIFF `bytes` are shown as, the one
/// [`craft_image_codecs::tiff_default_page`] gives: the first in the main directory chain that has a
/// width and height and is neither a reduced copy nor a mask. If the lookup finds no such image among
/// the directories it lists, it gives the first directory's image. No directory after an image that
/// meets those conditions is read. The result is `None` for other bytes or an unreadable first directory.
pub(crate) fn shown_page(bytes: &[u8]) -> Option<ShownPage> {
    let page = craft_image_codecs::tiff_default_page(bytes).ok()?;
    Some(ShownPage { page: page.index, ifd: usize::try_from(page.ifd_offset).ok()? })
}

/// [`shown_page`] when it is not the first directory, the one a decoder opens.
pub(crate) fn later_shown_page(bytes: &[u8]) -> Option<ShownPage> {
    shown_page(bytes).filter(|p| p.page > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little-endian TIFF of images of 2 × 1 pixels without pixel data, one for each NewSubfileType
    /// in `kinds`, and the offsets of their directories.
    fn file(kinds: &[u32]) -> (Vec<u8>, Vec<usize>) {
        // The number of entries, three entries and the offset of the next directory.
        let len = 2 + 3 * 12 + 4;
        let offsets: Vec<usize> = (0..kinds.len()).map(|i| 8 + i * len).collect();
        let mut file = b"II*\0\x08\0\0\0".to_vec();
        for (i, &kind) in kinds.iter().enumerate() {
            file.extend(3u16.to_le_bytes());
            for (tag, value) in [(254u16, kind), (256, 2), (257, 1)] {
                file.extend([tag, 4].iter().flat_map(|v| v.to_le_bytes()));
                file.extend([1, value].iter().flat_map(|v| v.to_le_bytes()));
            }
            let next = offsets.get(i + 1).map_or(0, |&at| at as u32);
            file.extend(next.to_le_bytes());
        }
        (file, offsets)
    }

    #[test]
    fn the_image_shown_is_the_first_that_is_not_a_reduced_copy_or_a_mask() {
        let (late, at) = file(&[1, 4, 0, 0]);
        let shown = Some(ShownPage { page: 2, ifd: at[2] });
        assert_eq!((shown_page(&late), later_shown_page(&late)), (shown, shown));
        for kinds in [[0, 0], [1, 4]] {
            let (first, at) = file(&kinds);
            assert_eq!(shown_page(&first), Some(ShownPage { page: 0, ifd: at[0] }), "{kinds:?}");
            assert_eq!(later_shown_page(&first), None, "{kinds:?}");
        }
    }

    /// The image shown is among the first 10,000 directories; a later one is not looked for.
    #[test]
    fn an_image_after_the_most_directories_that_are_listed_is_not_shown() {
        for (copies, page) in [(9_999, 9_999), (10_000, 0)] {
            let mut kinds = vec![1; copies];
            kinds.push(0);
            let (file, at) = file(&kinds);
            assert_eq!(shown_page(&file), Some(ShownPage { page, ifd: at[page] }), "{copies} reduced copies first");
        }
    }

    /// Other files, and a TIFF whose first directory isn't whole in the file, show no image.
    #[test]
    fn a_file_without_a_readable_first_directory_shows_no_image() {
        assert_eq!(shown_page(b"not an image"), None);
        assert_eq!(shown_page(b"II"), None);
        let (file, _) = file(&[0]);
        assert_eq!(shown_page(&file[..file.len() - 1]), None);
    }
}
