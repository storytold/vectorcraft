//! Tells a native file that was cut short or overwritten from a whole one, which this version may not open either.

use std::collections::BTreeMap;
use std::io::Read as _;

use craft_vectorcraft_format::{Contents, Image};
use flate2::read::GzDecoder;
use serde::de::IgnoredAny;
use vectorcraft_doc::source::Source;

use crate::unpack::{Limits, Unpacked};
use crate::{EXTENSION, FormatError, LEGACY_EXTENSION, base64_decode, is_compressed};

/// What is left of a native file that was cut short or overwritten ([`damage`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Damage {
    /// It can't be opened. It begins as a native file does, or it is empty or all zeros.
    Unreadable,
    /// It opens, without the color profiles whose data is missing.
    Incomplete,
    /// It can't be opened and does not begin as a native file does. It can be a whole file of another kind.
    Replaced,
}

/// The most bytes of JSON that [`damage`] unpacks for each MiB of a compressed file. More than this in all needs the free
/// memory for it.
const JSON_FOR_EACH_MIB: u64 = 256 << 20;

/// The damage of the file `bytes`, which stands where a native file was written. A file that can't be unpacked or is not
/// JSON is damaged. `None` for JSON that is whole and names no missing data, also for a later version's, and for a file that
/// is too large to check.
pub fn damage(bytes: &[u8]) -> Option<Damage> {
    damage_within(bytes, Limits { json: JSON_FOR_EACH_MIB, whole: JSON_FOR_EACH_MIB, chunk: 1 << 20, ..Limits::default() })
}

fn damage_within(bytes: &[u8], limits: Limits) -> Option<Damage> {
    match check(bytes, limits) {
        Ok(damage) => damage,
        Err(FormatError::NotVectorcraft(_)) => Some(if begins_as_written(bytes) { Damage::Unreadable } else { Damage::Replaced }),
        Err(_) => None,
    }
}

/// Does the file begin as VectorCraft writes one, as far as there is any of it, or is all of it zeros? ASCII whitespace is
/// left out of the comparison.
fn begins_as_written(bytes: &[u8]) -> bool {
    // A gzip signature cut after its first byte has no text.
    if bytes == [0x1f] {
        return true;
    }
    let mut unpacked = Vec::new();
    let text = if is_compressed(bytes) {
        let _ = GzDecoder::new(bytes).take(256).read_to_end(&mut unpacked);
        unpacked.as_slice()
    } else {
        bytes
    };
    [EXTENSION, LEGACY_EXTENSION].iter().any(|name| {
        let start = format!(r#"{{"format":"{name}","version":"#);
        text.iter().filter(|b| !b.is_ascii_whitespace()).zip(start.as_bytes()).all(|(a, b)| a == b)
    }) || text.iter().all(|b| *b == 0)
}

fn check(bytes: &[u8], limits: Limits) -> Result<Option<Damage>, FormatError> {
    let file = Unpacked::of_within(Source::Borrowed(bytes), limits)?;
    // Skipping a JSON string does not check its encoding.
    let Some(json) = std::str::from_utf8(file.json()).ok().filter(|json| serde_json::from_str::<IgnoredAny>(json).is_ok()) else {
        return Err(FormatError::NotVectorcraft("invalid JSON text".into()));
    };
    // Only a supported native file with readable contents names data that this version can look for.
    let (images, profiles) = Contents::<IgnoredAny>::read(json.as_bytes())
        .ok()
        .filter(|f| craft_vectorcraft_format::check(&f.format, f.version).is_ok())
        .map(|f| (f.images, f.profiles))
        .unwrap_or_default();
    let end = file.data_len()?;
    let lost = |entries: &BTreeMap<String, Image>| {
        entries.values().any(|entry| match entry.blob {
            Some([at, len]) => at.checked_add(len).is_none_or(|to| to > end),
            None => base64_decode(&entry.data).is_none(),
        })
    };
    Ok(if lost(&images) { Some(Damage::Unreadable) } else { lost(&profiles).then_some(Damage::Incomplete) })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::Write as _;

    use craft_geom::Affine;
    use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind};

    use super::*;
    use crate::{INLINE_MAX, SaveOptions, VERSION, json_part, load_file, save_with};

    /// A file with an `image` or a color profile of `len` bytes, which compression does not shrink. They are after the
    /// JSON when there are more than [`INLINE_MAX`].
    fn saved(image: bool, compress: bool, len: usize) -> Vec<u8> {
        let mut state = 7u32;
        let data: Vec<u8> = std::iter::repeat_with(|| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state.to_be_bytes()[0]
        })
        .take(len)
        .collect();
        let mut doc = Document::new(10.0, 10.0);
        let mut options = SaveOptions { compress, ..Default::default() };
        if image {
            doc.images.insert("k".into(), ImageBlob::new("image/png", data));
            let (layer, id) = (doc.layers[0].id, doc.alloc_id());
            let object =
                ImageObject { key: "k".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            doc.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(object)))).unwrap();
        } else {
            options.profiles.insert("Press".into(), data);
        }
        save_with(&doc, &options).unwrap()
    }

    /// A cut anywhere is damage: a file that doesn't open is unreadable, and one that opens without its color profile is
    /// incomplete.
    #[test]
    fn a_file_cut_short_anywhere_is_damaged() {
        for (image, compress) in [(false, false), (false, true), (true, false), (true, true)] {
            let whole = saved(image, compress, INLINE_MAX + 1);
            assert_eq!(damage(&whole), None, "image {image}, compressed {compress}");
            let mut cuts: BTreeSet<usize> = (0..whole.len()).step_by(127).collect();
            cuts.extend(0..=32);
            if !compress {
                let end = json_part(&whole).len();
                cuts.extend(end - 2..end + 14);
            }
            cuts.insert(whole.len() - 1);
            let mut found = BTreeSet::new();
            for cut in cuts {
                let opens = load_file(&whole[..cut]).is_ok();
                found.insert(opens);
                let expected = if opens { Damage::Incomplete } else { Damage::Unreadable };
                assert_eq!(damage(&whole[..cut]), Some(expected), "image {image}, compressed {compress}, {cut} of {} bytes", whole.len());
            }
            assert_eq!(found.contains(&true), !image && !compress);
        }
    }

    /// Zeros, or bytes that are no text, in the middle of a file are damage, and so is an image whose data is missing. JSON
    /// that is whole is not when it is a later version's file or another program's.
    #[test]
    fn an_overwritten_file_is_damaged_and_one_of_another_shape_is_not() {
        let whole = saved(false, false, INLINE_MAX + 1);
        let member = whole.windows(10).position(|w| w == br#""document""#).unwrap();
        for with in [0, 0xFF] {
            let mut overwritten = whole.clone();
            overwritten[member..member + 4].fill(with);
            assert!(load_file(&overwritten).is_err(), "{with}");
            assert_eq!(damage(&overwritten), Some(Damage::Unreadable), "{with}");
        }
        assert_eq!(damage(&[0; 4096]), Some(Damage::Unreadable));
        let later = format!(r#"{{"format":"vectorcraft","version":{},"document":{{}}}}"#, VERSION + 1);
        let missing_image = |name, version| {
            format!(r#"{{"format":"{name}","version":{version},"document":{{}},"images":{{"k":{{"mime":"image/png","data":"","blob":[0,9]}}}}}}"#)
        };
        assert_eq!(damage(missing_image(EXTENSION, VERSION).as_bytes()), Some(Damage::Unreadable));
        let later_with_image = missing_image(EXTENSION, VERSION + 1);
        let other_with_image = missing_image("other", VERSION);
        for text in [
            later.as_str(),
            r#"{"format":"vectorcraft","version":5,"document":7}"#,
            r#"{"name":"Plan"}"#,
            later_with_image.as_str(),
            other_with_image.as_str(),
        ] {
            assert!(load_file(text.as_bytes()).is_err(), "{text}");
            assert_eq!(damage(text.as_bytes()), None, "{text}");
        }
    }

    /// A file of another kind is told from what is left of a native one, also when it is compressed.
    #[test]
    fn another_kind_of_file_is_told_from_a_damaged_one() {
        let json_lines = b"{\"format\":\"other\",\"version\":1}\n{\"format\":\"other\",\"version\":1}\n";
        for other in [&b"%PDF-1.7\n"[..], b"Plan\n", b"\0\0\x01\0", json_lines] {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            gz.write_all(other).unwrap();
            let compressed = gz.finish().unwrap();
            for file in [other, compressed.as_slice(), &compressed[..compressed.len() - 1]] {
                assert_eq!(damage(file), Some(Damage::Replaced), "{other:?}");
            }
        }
    }

    /// Data in the JSON that is no base64 is lost like data that the file ends before.
    #[test]
    fn overwritten_data_in_the_json_is_damage() {
        for (image, expected) in [(true, Damage::Unreadable), (false, Damage::Incomplete)] {
            let mut file = saved(image, false, 30);
            assert_eq!(damage(&file), None, "image {image}");
            let data = file.windows(8).position(|w| w == b"\"data\":\"").unwrap() + 8;
            file[data] = b'!';
            assert_eq!(load_file(&file).is_ok(), !image, "image {image}");
            assert_eq!(damage(&file), Some(expected), "image {image}");
        }
    }

    /// A compressed file is not checked when its JSON does not fit the free memory, or when there is more data after the
    /// JSON than the limit.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_compressed_file_that_is_too_large_to_check_is_not_called_damaged() {
        use vectorcraft_doc::source::with_free;
        // More data than is unpacked to look for the end of the JSON.
        let len = 100_000;
        let whole = saved(false, true, len);
        let cut = &whole[..whole.len() - 1];
        let json = |free| with_free(Some(free), None, || damage_within(cut, Limits { json: 16, chunk: 1, ..Limits::default() }));
        assert_eq!([json(0), json(u64::MAX)], [None, Some(Damage::Unreadable)]);
        let data = |blobs| damage_within(cut, Limits { blobs, ..Limits::default() });
        assert_eq!([data(len as u64 - 1), data(len as u64)], [None, Some(Damage::Unreadable)]);
    }
}
