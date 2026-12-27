pub(crate) use vectorcraft_engine::cmd::fileio::{ScreenSize, screen_first_file as first_file};

mod tests {
    use super::ScreenSize;

    #[test]
    fn the_filename_pattern_uses_the_hosts_clock_for_export_and_preview() {
        use std::sync::Arc;

        use serde_json::json;
        use vectorcraft_doc::metadata::{civil, output_time_with_clock};

        let time = 1_023_235_200;
        let store = Arc::new(crate::cmd::recovery::MemoryStore::without_locks());
        store.set_now(time);
        let mut s = crate::Session::new();
        s.recovery.set_store(store);
        s.execute("file.new", &json!({})).unwrap();
        s.execute("shape.rectangle", &json!({"x":10,"y":10,"width":20,"height":30})).unwrap();

        let [year, month, day, ..] = civil(output_time_with_clock(|| Some(time)).unwrap());
        let expected = format!("Proof-{year:04}{month:02}{day:02}.svg");
        let mut params = json!({"name":"Proof-<date>","formats":[{"format":"svg"}]});
        assert_eq!(super::first_file(&s, &params).unwrap(), expected, "the example uses the host clock");
        let files = s.execute("document.exportForScreens", &params).unwrap();
        let files = files["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["name"], expected, "the exported file uses the same date");

        params["date"] = json!("2010-02-03");
        assert_eq!(super::first_file(&s, &params).unwrap(), "Proof-20100203.svg", "an explicit date takes precedence");
    }

    #[test]
    fn size_parse_refuses_signs_and_exponents() {
        for s in ["+2x", "+2", "+100w", "+100h", "+72ppi", "-2x", "1e2", "2e0w"] {
            assert_eq!(ScreenSize::parse(s), None, "{s}");
        }
        assert_eq!(ScreenSize::parse("2x"), Some(ScreenSize::Scale(2.0)));
        assert_eq!(ScreenSize::parse("1.5"), Some(ScreenSize::Scale(1.5)));
        assert_eq!(ScreenSize::parse("100W"), Some(ScreenSize::Width(100.0)));
        assert_eq!(ScreenSize::parse("72ppi"), Some(ScreenSize::Ppi(72.0)));
    }
}
