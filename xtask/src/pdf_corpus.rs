//! Published PDF inputs for the engine's headless import checks.
use crate::{corpus_fetch, root};

const MANIFEST: &str = include_str!("../pdf-corpus.sha256");

const SOURCES: &[(&str, &str)] = &[
    ("03-clipping.pdf", "speedata/insidepdf-examples/03b199f8c69a7f1b74b5f27a3f8f8fe63c2c44e5/03-clipping.pdf"),
    ("invoice.pdf", "hugopl/invoicegenerator/38dd0b664076d6102f135961e4c74e0a578dd833/examples/invoice.pdf"),
    ("sample-10-pages.pdf", "tinytoolkit-org/pdf-sample-files/4fd733c47ead5446b06372ab910cb78d1c7da55e/out/sample-10-pages.pdf"),
    ("world_models.pdf", "AFanthomme/OpenSourceDiagrams/4be511243c7d147563a3a8e996cdb5b1026fef19/world_models.pdf"),
];

fn source(name: &str) -> Option<&'static str> {
    SOURCES.iter().find_map(|&(file, path)| (file == name).then_some(path))
}

pub fn fetch() -> Result<(), String> {
    let entries = corpus_fetch::entries(MANIFEST, "PDF corpus", |name| source(name).is_some())?;
    if entries.is_empty() {
        return Err("PDF corpus manifest is empty".into());
    }
    let count = entries.len();
    let dest = root().join("corpus/pdf");
    let url = |name: &str| {
        source(name).map(|path| format!("https://raw.githubusercontent.com/{path}")).ok_or_else(|| format!("no pinned source for {name}"))
    };
    corpus_fetch::fetch_into(&dest, entries, "xtask/pdf-corpus.sha256", url, corpus_fetch::https_downloader())?;
    println!("PDF corpus: {count} files verified in {}", dest.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_manifest_matches_all_pinned_sources() {
        let entries = corpus_fetch::entries(MANIFEST, "PDF corpus", |name| source(name).is_some()).unwrap();
        assert_eq!(entries.len(), 4);
        for &(name, _) in SOURCES {
            assert!(entries.iter().any(|entry| entry.name == name), "missing PDF manifest entry for {name}");
        }
    }
}
