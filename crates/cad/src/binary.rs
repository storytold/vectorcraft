//! Binary DXF: a drawing's ASCII group codes in the binary form of the DXF Reference ("Binary DXF
//! Files"): a 22-byte sentinel, then each group code and its value as bytes. Group codes take 2
//! bytes from R14 on. In R12 and R13 they take 1 byte, and a code that doesn't fit is the byte 255
//! followed by the code in 2 bytes.

use craft_dxf::{Kind, Tag, Value, kind_of, write_binary};

use crate::DxfVersion;
use crate::import::BINARY_SENTINEL;

/// The first group code that the 1-byte layout writes as 255 and 2 bytes.
const ESCAPED: u16 = 255;

/// The ASCII DXF `ascii`, of `version`, as a binary DXF holding the same groups. An error when a
/// value doesn't fit its group's 16 bits, as the point count of a very long curve may not.
pub(crate) fn from_ascii(ascii: &[u8], version: DxfVersion) -> Result<Vec<u8>, String> {
    let failed = |e: craft_dxf::DxfError| format!("the binary DXF can't be written: {e}");
    // The drawing is the export's own, so the limit for opened files doesn't apply.
    let mut tags = craft_dxf::parse_with_limit(ascii, usize::MAX).map_err(failed)?;
    // Only a table's largest number of entries is this large in group 70, and readers count the entries.
    let most = i64::from(i16::MAX);
    for t in tags.iter_mut().filter(|t| t.code == 70 && t.i64() > most) {
        t.value = Value::Int(most);
    }
    // `write_binary` would write another number for one of these.
    let too_large = |t: &&Tag| kind_of(t.code) == Kind::Int16 && t.value.checked_i64().is_some_and(|i| i16::try_from(i).is_err());
    if let Some(t) = tags.iter().find(too_large) {
        let (code, value) = (t.code, t.value.as_i64());
        return Err(format!(
            "the binary DXF can't be written: {value} in group {code} doesn't fit in 16 bits, as in a curve with too many points; export an ASCII DXF instead"
        ));
    }
    let written = if version >= DxfVersion::R14 { write_binary(&tags, version.utf8()) } else { one_byte_codes(&tags) };
    written.map_err(failed)
}

/// `tags` in the R12 and R13 layout. No tag may hold more than 127 bytes of binary data, which
/// `write_binary` splits over several groups; one read from an ASCII DXF's line doesn't.
fn one_byte_codes(tags: &[Tag]) -> craft_dxf::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(BINARY_SENTINEL.len() + tags.len() * 12);
    out.extend_from_slice(BINARY_SENTINEL);
    for tag in tags {
        let group = write_binary(std::slice::from_ref(tag), false)?;
        // A code outside 16 bits writes no group.
        let Some((code, value)) = group.get(BINARY_SENTINEL.len()..).and_then(|g| g.split_first_chunk::<2>()) else { continue };
        match u8::try_from(u16::from_le_bytes(*code)) {
            Ok(short) if u16::from(short) < ESCAPED => out.push(short),
            _ => {
                out.push(u8::MAX);
                out.extend_from_slice(code);
            }
        }
        out.extend_from_slice(value);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes after the sentinel.
    fn body(ascii: &[u8], version: DxfVersion) -> Vec<u8> {
        from_ascii(ascii, version).unwrap().strip_prefix(BINARY_SENTINEL).expect("the sentinel").to_vec()
    }

    #[test]
    fn group_codes_take_one_byte_before_r14_and_two_from_it() {
        let ascii = b"  0\nLINE\n 62\n5\n1001\nAPP\n255\nx\n  0\nEOF\n";
        let one = b"\0LINE\0\x3e\x05\0\xff\xe9\x03APP\0\xff\xff\0x\0\0EOF\0";
        let two = b"\0\0LINE\0\x3e\0\x05\0\xe9\x03APP\0\xff\0x\0\0\0EOF\0";
        assert_eq!(body(ascii, DxfVersion::R12), one);
        assert_eq!(body(ascii, DxfVersion::R13), one);
        assert_eq!(body(ascii, DxfVersion::R14), two);
        assert_eq!(body(ascii, DxfVersion::R2018), two);
    }

    /// Text outside ASCII is a `\U+XXXX` escape before 2007 and UTF-8 from it, as in ASCII DXF.
    #[test]
    fn text_outside_ascii_follows_the_version() {
        let ascii = "  1\nß\n  0\nEOF\n".as_bytes();
        assert_eq!(body(ascii, DxfVersion::R12), b"\x01\\U+00DF\0\0EOF\0");
        assert_eq!(body(ascii, DxfVersion::R2004), b"\x01\0\\U+00DF\0\0\0EOF\0");
        assert_eq!(body(ascii, DxfVersion::R2007), "\x01\0ß\0\0\0EOF\0".as_bytes());
    }

    /// A curve's knot and point counts (72 and 73) are 16-bit in a binary DXF; 90 to 99 have 32 bits.
    #[test]
    fn a_count_past_16_bits_is_an_error() {
        for version in [DxfVersion::R13, DxfVersion::R2018] {
            assert!(from_ascii(b" 72\n32767\n 62\n-7\n 90\n40000\n  0\nEOF\n", version).is_ok(), "{version:?}");
            for count in ["32768", "70000"] {
                let e = from_ascii(format!(" 72\n{count}\n  0\nEOF\n").as_bytes(), version).unwrap_err();
                assert!(e.contains(&format!("{count} in group 72")) && e.contains("ASCII"), "{version:?}: {e}");
            }
        }
    }

    /// A table of more entries than 16 bits count writes the largest number they hold.
    #[test]
    fn a_table_of_very_many_entries_is_written() {
        let table = b"  0\nTABLE\n  2\nLAYER\n 70\n40000\n  0\nEOF\n";
        assert_eq!(body(table, DxfVersion::R12), b"\0TABLE\0\x02LAYER\0\x46\xff\x7f\0EOF\0");
        assert_eq!(body(table, DxfVersion::R2018), b"\0\0TABLE\0\x02\0LAYER\0\x46\0\xff\x7f\0\0EOF\0");
    }

    #[test]
    fn groups_that_cannot_be_read_or_encoded_are_an_error() {
        for ascii in [&b"not a code\nx\n"[..], b" 62\nred\n  0\nEOF\n"] {
            for version in [DxfVersion::R12, DxfVersion::R2018] {
                let e = from_ascii(ascii, version).unwrap_err();
                assert!(e.starts_with("the binary DXF can't be written: "), "{version:?}: {e}");
            }
        }
    }
}
