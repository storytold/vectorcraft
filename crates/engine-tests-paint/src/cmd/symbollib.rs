use std::sync::Arc;

use vectorcraft_doc::{Document, Node, NodeId, Symbol};

pub(crate) use vectorcraft_engine::cmd::symbollib::*;

mod tests {
    use super::*;

    /// A library made from thousands of symbols holds them all, once each, in the panel order of
    /// the document they came from, a name given twice kept at its first place.
    #[test]
    fn many_symbols_keep_their_panel_order() {
        let mut src = Document::new(100.0, 100.0);
        let n = 4000;
        // Names out of alphabetical order, so the order kept is the panel's.
        src.symbols = (0..n)
            .map(|i| Symbol { name: format!("s{}", (i * 7919) % n), art: Arc::new(Node::group(NodeId(i as u64 + 1), vec![])), dynamic: false })
            .collect();
        let lib = SymbolLibrary::from_document(&src, &[], "Many".into()).unwrap();
        let names = |d: &Document| d.symbols.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&lib.doc), names(&src));
        let picked = ["s3".to_string(), "s1".to_string()];
        let lib = SymbolLibrary::from_document(&src, &picked, "Two".into()).unwrap();
        let order = |name: &str| src.symbols.iter().position(|s| s.name == name);
        let mut want = vec!["s3", "s1"];
        want.sort_by_key(|n| order(n));
        assert_eq!(names(&lib.doc), want);
        assert!(SymbolLibrary::from_document(&src, &["nope".to_string()], "None".into()).is_err());
    }
}
