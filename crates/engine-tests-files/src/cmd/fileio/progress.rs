use vectorcraft_doc::cancel;

pub(crate) use vectorcraft_engine::cmd::fileio::progress::*;

mod tests {
    use super::*;

    #[test]
    fn a_raster_export_counts_its_artboards_and_stops_once_cancelled() {
        let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
        let second = doc.artboards[0].clone();
        doc.artboards.push(second);
        let p = Progress::new();
        assert_eq!(p.fraction(), None, "nothing reported yet");
        let png = scope(&p, || super::super::encode_all(&doc, "png", &serde_json::json!({"useArtboards": true})));
        assert!(png.is_ok(), "{:?}", png.err());
        assert_eq!(p.counts(), (1, 2), "the step under way when the last artboard started");
        p.cancel();
        let r = scope(&p, || super::super::encode_all(&doc, "png", &serde_json::json!({"useArtboards": true})));
        assert!(matches!(r, Err(crate::EngineError::Cancelled)), "{:?}", r.err());
        assert!(!cancel::is_cancelled(), "the scope ended");
    }

    /// A plug-in's reports count as a share of the work, not as artboards or files.
    #[test]
    fn a_plugin_s_reports_count_as_a_share_of_the_work() {
        let p = Progress::new();
        scope(&p, || cancel::progress(1, 4, "artboard"));
        assert_eq!((p.counts(), p.counts_share()), ((1, 4), false));
        scope(&p, || cancel::progress(3, 8, vectorcraft_plugins::host::PROGRESS_STEP));
        assert_eq!((p.counts(), p.counts_share()), ((3, 8), true));
    }
}
