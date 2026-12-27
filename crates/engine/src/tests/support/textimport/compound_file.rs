/// A compound file holding `streams`.
pub(crate) fn compound_file(streams: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cf = cfb::CompoundFile::create(std::io::Cursor::new(Vec::new())).unwrap();
    for (name, bytes) in streams {
        std::io::Write::write_all(&mut cf.create_stream(name).unwrap(), bytes).unwrap();
    }
    cf.flush().unwrap();
    cf.into_inner().into_inner()
}
