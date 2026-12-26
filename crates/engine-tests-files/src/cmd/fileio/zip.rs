pub(crate) use vectorcraft_engine::cmd::fileio::zip::*;

mod limit_tests {
    use super::*;

    #[test]
    fn max_files_round_trip_through_the_reader() {
        let at_limit: Vec<(String, &[u8])> = (0..65534).map(|i| (format!("{i}"), &[][..])).collect();
        assert!(Archive::open(&store(&at_limit).unwrap(), usize::MAX).is_ok());
        let deflated = deflate(&at_limit, FIXED_TIME, || false).unwrap();
        assert!(Archive::open(&deflated, usize::MAX).is_ok());
        let over: Vec<(String, &[u8])> = (0..65535).map(|i| (format!("{i}"), &[][..])).collect();
        assert!(store(&over).is_err());
        assert!(deflate(&over, FIXED_TIME, || false).is_err());
    }
}
