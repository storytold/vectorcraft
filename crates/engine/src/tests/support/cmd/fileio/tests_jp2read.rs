const JP2: &[u8] = include_bytes!("../../../../../tests/fixtures/jpeg2000/checker.jp2");

const RAW: &[u8] = include_bytes!("../../../../../tests/fixtures/jpeg2000/checker-raw.j2k");

fn boxed(ty: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = ((data.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend(ty);
    out.extend(data);
    out
}
