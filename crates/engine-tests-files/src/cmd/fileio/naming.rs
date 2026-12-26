use vectorcraft_engine::cmd::fileio::{
    FileNameParts as NameParts, parse_file_date as parse_date, render_file_name as render, screen_name_uses_clock as uses_clock,
};

mod tests {
    use super::*;

    include!("../../../../engine/src/tests/support/cmd/fileio/naming/tests.rs");

    #[test]
    fn the_example_from_the_request() {
        assert_eq!(render("COMPANY-Logo-<filename>-####-YYYYMMDD.ext", &parts()), "COMPANY-Logo-Brand-0007-20261016");
    }

    #[test]
    fn only_date_and_time_tokens_use_the_clock() {
        assert!(uses_clock("Proof-YYYY-MM-DD"));
        assert!(uses_clock("Proof-<date>"));
        assert!(uses_clock("Proof-<time>"));
        assert!(uses_clock("Proof-<mm>"));
        assert!(!uses_clock("<filename>-####"));
    }

    #[test]
    fn no_name_climbs_out_of_its_folder() {
        let p = NameParts { name: "../../etc", ..parts() };
        let n = render("a/b\\c:<name>", &p);
        assert!(!n.contains('/') && !n.contains('\\') && !n.contains(':'), "{n}");
        // Nor any other character Windows does not allow in a file name, typed or put in.
        let p = NameParts { name: "<a>\"b|c?d*\u{0}\u{1f}", ..parts() };
        assert_eq!(render("<name>|?*\u{1}", &p), "-a--b-c-d-------");
        // A long counter is padded, a short run is not cut.
        assert_eq!(render("########", &NameParts { counter: 123, ..parts() }), "00000123");
        assert_eq!(render("#", &NameParts { counter: 12345, ..parts() }), "12345");
    }

    /// Many `<` without a `>`, or before one far away, are each looked at once.
    #[test]
    fn unmatched_brackets_are_read_in_one_pass() {
        let p = parts();
        let n = 200_000;
        assert_eq!(render(&"<".repeat(n), &p), "-".repeat(n));
        assert_eq!(render(&format!("{}<name>", "<".repeat(n)), &p), format!("{}Dark", "-".repeat(n)));
        assert_eq!(render("<a<name>>", &p), "-aDark-");
    }

    #[test]
    fn dates_are_strict_about_hyphens_and_days() {
        for bad in ["2026-1-011", "2-0-2-6-1-0-1-6", "2026--10--16", "2026-02-31", "2026-10-16-", "202610-16"] {
            assert_eq!(parse_date(bad), None, "{bad}");
        }
        assert_eq!(parse_date("2024-02-29"), Some([2024, 2, 29, 0, 0, 0]));
    }

    #[test]
    fn dates_parse() {
        assert_eq!(parse_date("2026-10-16"), Some([2026, 10, 16, 0, 0, 0]));
        assert_eq!(parse_date("20261016"), Some([2026, 10, 16, 0, 0, 0]));
        for bad in ["", "2026-13-01", "2026-1-1", "today", "2026-10-1x"] {
            assert_eq!(parse_date(bad), None, "{bad}");
        }
    }
}
