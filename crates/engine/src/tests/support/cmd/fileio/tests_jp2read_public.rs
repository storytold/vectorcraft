fn with_resolution(children: &[Vec<u8>]) -> Vec<u8> {
    let mut file = JP2.to_vec();
    let at = file.windows(4).position(|w| w == b"jp2h").unwrap() - 4;
    let old_len = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let mut header = file[at + 8..at + old_len].to_vec();
    if !children.is_empty() {
        header.extend(boxed(b"res ", &children.concat()));
    }
    file.splice(at..at + old_len, boxed(b"jp2h", &header));
    file
}

fn res(ty: &[u8; 4], vr: u16, hr: u16) -> Vec<u8> {
    let mut data = Vec::new();
    for n in [vr, hr] {
        data.extend(n.to_be_bytes());
        data.extend(254u16.to_be_bytes());
    }
    data.extend([2, 2]);
    boxed(ty, &data)
}
