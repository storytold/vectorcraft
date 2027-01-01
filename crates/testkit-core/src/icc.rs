//! ICC profiles with lookup tables for some rendering intents only (ICC.1:2022), for tests of how
//! colors convert with them: a hand-written one, and any profile without some of its tables.

/// The D50 white point, as s15Fixed16 numbers.
const D50: [u32; 3] = [0x0000_F6D6, 0x0001_0000, 0x0000_D32D];

/// X, Y and Z of sRGB's red, green and blue primaries, adapted to D50.
const PRIMARIES: [[f64; 3]; 3] = [[0.4361, 0.2225, 0.0139], [0.3851, 0.7169, 0.0971], [0.1431, 0.0606, 0.7141]];

/// An RGB profile (version 2.1, display class, XYZ connection space) whose one table has the tag
/// `table`: `A2B0` for the perceptual intent, `A2B1` for the colorimetric ones and `A2B2` for
/// saturation. Its numbers are linear light in sRGB's primaries, so a channel at 100 of 255 is 168 in
/// sRGB, and nothing converts into it.
pub fn linear_rgb(table: &[u8; 4]) -> Vec<u8> {
    let mut lut = b"mft2\0\0\0\0\x03\x03\x02\0".to_vec();
    // The identity matrix, as s15Fixed16 numbers, then two entries for each input and output curve.
    lut.extend([1u32, 0, 0, 0, 1, 0, 0, 0, 1].iter().flat_map(|v| (v << 16).to_be_bytes()));
    lut.extend([0, 2, 0, 2]);
    lut.extend([0, 0, 0xFF, 0xFF].repeat(3));
    // The two grid points of each channel, blue varying fastest. 32,768 is 1.0.
    for corner in 0..8u8 {
        let on = [corner & 4, corner & 2, corner & 1];
        for axis in 0..3 {
            let sum: f64 = PRIMARIES.iter().zip(on).filter(|(_, on)| *on > 0).map(|(primary, _)| primary[axis]).sum();
            lut.extend(((sum * 32_768.0).round() as u16).to_be_bytes());
        }
    }
    lut.extend([0, 0, 0xFF, 0xFF].repeat(3));
    let white = [b"XYZ \0\0\0\0".to_vec(), D50.map(u32::to_be_bytes).concat()].concat();
    // The header, a tag table of two entries, and their data.
    let table_at = 128 + 4 + 2 * 12;
    let white_at = table_at + lut.len();
    let size = white_at + white.len();
    let number = |v: usize| u32::try_from(v).unwrap().to_be_bytes();
    let mut icc = vec![0; 128];
    icc[..4].copy_from_slice(&number(size));
    icc[8..10].copy_from_slice(&[2, 0x10]);
    icc[12..24].copy_from_slice(b"mntrRGB XYZ ");
    icc[36..40].copy_from_slice(b"acsp");
    icc[68..80].copy_from_slice(&white[8..]);
    icc.extend(number(2));
    for (tag, at, len) in [(table, table_at, lut.len()), (b"wtpt", white_at, white.len())] {
        icc.extend([tag.as_slice(), &number(at), &number(len)].concat());
    }
    icc.extend(lut);
    icc.extend(white);
    icc
}

/// The profile `icc` without its lookup tables of the tags `tables`, such as `A2B2`. Their entries
/// stay in its tag table under names that no reader looks for.
pub fn without_tables(icc: &[u8], tables: &[&[u8; 4]]) -> Vec<u8> {
    let mut icc = icc.to_vec();
    let count = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    let (entries, _) = icc[132..132 + 12 * count].as_chunks_mut::<12>();
    for table in tables {
        let entry = entries.iter_mut().find(|entry| entry.starts_with(*table));
        entry.unwrap_or_else(|| panic!("the profile has no {} table", table.escape_ascii()))[0] = b'x';
    }
    icc
}
