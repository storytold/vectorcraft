//! `select.storedPath`, the Actions panel's Select Path step: the step stores a path's id and a
//! fingerprint of it, and playback selects that path only while it is still there unchanged and
//! can be selected.

use std::io::Write;

#[test]
fn the_hash_is_fnv_1a_64() {
    // The published FNV-1a 64-bit test values for "", "a" and "foobar".
    for (bytes, want) in [(&b""[..], 0xcbf2_9ce4_8422_2325_u64), (b"a", 0xaf63_dc4c_8601_ec8c), (b"foobar", 0x8594_4171_f739_67e8)] {
        let mut h = crate::cmd::select::Fnv::default();
        h.write_all(bytes).unwrap();
        assert_eq!(h.0, want, "{bytes:?}");
    }
}
