//! MacBinary, the wrapper that keeps a Macintosh file's two forks in one file: a 128-byte header,
//! then the data fork, which is the drawing, then the resource fork, which is not read.

use std::ops::Range;

/// The size of the header, and so the offset of the data fork.
const HEADER: usize = 128;

/// The data fork of a MacBinary file, as far as `bytes` reach. `None` when `bytes` do not start
/// with a whole, valid MacBinary header.
pub(crate) fn data_fork(bytes: &[u8]) -> Option<&[u8]> {
    bytes.get(data_fork_range(bytes, bytes.len())?)
}

/// Where the data fork is in a MacBinary file of `len` bytes that starts with `head`, as far as the
/// file reaches. `None` when `head` does not start with a whole, valid MacBinary header.
pub(crate) fn data_fork_range(head: &[u8], len: usize) -> Option<Range<usize>> {
    let header = head.first_chunk::<HEADER>()?;
    if !names_a_file(header) {
        return None;
    }
    // MacBinary II and III store a checksum. The first version leaves the end of the header zero.
    let checksum = u16::from_be_bytes([header[124], header[125]]);
    if crc16(&header[..124]) != checksum && header[99..].iter().any(|&b| b != 0) {
        return None;
    }
    let fork = u32::from_be_bytes([header[83], header[84], header[85], header[86]]) as usize;
    (fork > 0).then(|| HEADER..HEADER.saturating_add(fork).min(len))
}

/// Whether `bytes` start with the fixed fields of a MacBinary header, so that a file name follows
/// at byte 2. The checksum and the length of the data fork can still be wrong.
pub(crate) fn has_name_field(bytes: &[u8]) -> bool {
    bytes.first_chunk::<HEADER>().is_some_and(names_a_file)
}

/// The format's own test: these three bytes are zero and the file name has 1 to 63 bytes.
fn names_a_file(header: &[u8; HEADER]) -> bool {
    header[0] == 0 && header[74] == 0 && header[82] == 0 && (1..=63).contains(&header[1])
}

/// The CRC-16 of MacBinary: polynomial 0x1021, starting at zero, high bit first.
pub(crate) fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |crc, &b| (0..8).fold(crc ^ (u16::from(b) << 8), |crc, _| if crc & 0x8000 == 0 { crc << 1 } else { (crc << 1) ^ 0x1021 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth;

    #[test]
    fn the_checksum_matches_its_published_check_value() {
        assert_eq!(crc16(b"123456789"), 0x31C3);
    }

    #[test]
    fn the_data_fork_ends_where_the_header_says() {
        let file = synth::macbinary(b"Name", b"data fork");
        assert!(file.len() > HEADER + 9, "padding and a resource fork follow");
        assert_eq!(data_fork(&file), Some(&b"data fork"[..]));
        assert_eq!(data_fork(&file[..HEADER + 4]), Some(&b"data"[..]), "a prefix gives what has arrived");
        assert_eq!(data_fork(&file[..HEADER - 1]), None);
    }

    #[test]
    fn a_header_with_any_invalid_field_is_not_macbinary() {
        // Valid without its checksum, as the first version of the format is.
        let mut first = synth::macbinary(b"Name", b"data fork");
        first[99..HEADER].fill(0);
        assert!(data_fork(&first).is_some());
        for (at, value) in [(0, 1), (1, 0), (1, 64), (74, 1), (82, 1), (86, 0), (99, 1), (127, 1)] {
            let mut file = first.clone();
            file[at] = value;
            assert_eq!(data_fork(&file), None, "byte {at} = {value}");
        }
        let mut damaged = synth::macbinary(b"Name", b"data fork");
        damaged[2] ^= 1;
        assert_eq!(data_fork(&damaged), None, "the checksum no longer matches");
    }
}
