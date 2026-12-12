//! Behavioral checks for pinned, independently published PDFs.
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use vectorcraft_doc::{Document, NodeKind};
use vectorcraft_engine::cmd::fileio::{LoadOptions, load_with};
use vectorcraft_pdf::TextAs;
use vectorcraft_render::Renderer;

const MANIFEST: &str = include_str!("../../../../xtask/pdf-corpus.sha256");

fn corpus_dir() -> Option<PathBuf> {
    let required = match std::env::var("PDF_CORPUS_REQUIRED").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("") => false,
        Ok("1") => true,
        _ => panic!("PDF_CORPUS_REQUIRED accepts only an empty value or 1"),
    };
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/pdf");
    if !corpus.try_exists().unwrap() && !required {
        println!("skipped: PDF corpus absent; run `cargo xtask corpus --pdf`");
        return None;
    }
    Some(corpus)
}

fn open_pdf(corpus: &Path, name: &str, text_as: TextAs) -> Document {
    let (sha, size) = MANIFEST
        .lines()
        .find_map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            match fields.as_slice() {
                [sha, size, file] if *file == name => Some((*sha, size.parse::<u64>().unwrap())),
                _ => None,
            }
        })
        .unwrap_or_else(|| panic!("{name}: no PDF corpus pin"));
    let path = corpus.join(name);
    let metadata = fs::symlink_metadata(&path).unwrap_or_else(|e| panic!("{name}: {e}; run `cargo xtask corpus --pdf`"));
    assert!(metadata.is_file(), "{name}: expected a regular file");
    assert_eq!(metadata.len(), size, "{name}: wrong pinned size");
    let mut bytes = Vec::new();
    fs::File::open(&path).unwrap().take(size + 1).read_to_end(&mut bytes).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&bytes)), sha, "{name}: wrong pinned SHA-256");
    let loaded = load_with(name, &bytes, &LoadOptions { text_as, ..Default::default() }).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(!loaded.preview_only, "{name} opened as a preview: {:?}", loaded.warnings);
    loaded.doc
}

fn render_first_board(doc: &Document, scale: f64) -> image::RgbaImage {
    let rendered = Renderer::new().render_region(doc, doc.artboards[0].rect, scale, true);
    image::RgbaImage::from_raw(rendered.width, rendered.height, rendered.to_straight()).unwrap()
}

#[test]
fn published_clip_keeps_the_star_interior_and_hides_the_rest_of_the_square() {
    let Some(corpus) = corpus_dir() else { return };
    let doc = open_pdf(&corpus, "03-clipping.pdf", TextAs::Text);
    let page = render_first_board(&doc, 1.0);
    // Poppler at 72 dpi. Both points lie inside the filled square in the source stream.
    assert!(page.get_pixel(85, 85)[0] < 20, "fill inside the star disappeared");
    assert!(page.get_pixel(48, 53)[0] > 240, "fill leaked outside the star");
}

#[test]
fn invoice_outlines_keep_the_embedded_headline_glyph() {
    let Some(corpus) = corpus_dir() else { return };
    let doc = open_pdf(&corpus, "invoice.pdf", TextAs::Outlines);
    let page = render_first_board(&doc, 0.75);
    // Poppler at 54 dpi. The probes sit in the two thick strokes and counter of the bold O in INVOICE.
    assert!(page.get_pixel(343, 92)[0] < 40 && page.get_pixel(357, 92)[0] < 40, "invoice headline lost its bold glyph shape");
    assert!(page.get_pixel(351, 92)[0] > 235, "invoice headline lost the counter in its O");
}

#[test]
fn numbered_pages_keep_their_content_on_the_corresponding_artboards() {
    let Some(corpus) = corpus_dir() else { return };
    let doc = open_pdf(&corpus, "sample-10-pages.pdf", TextAs::Text);
    assert_eq!(doc.artboards.len(), 10, "one artboard per source page");
    for (index, board) in doc.artboards.iter().enumerate() {
        let marker = format!("Page {} of 10", index + 1);
        let mut on_board = false;
        doc.walk(|node| {
            if let NodeKind::Text(text) = &node.kind
                && text.plain_text().contains(&marker)
                && node.geometric_bounds().is_some_and(|bounds| board.rect.contains(bounds.center()))
            {
                on_board = true;
            }
        });
        assert!(on_board, "the source marker {marker:?} is missing from its artboard");
    }
}

#[test]
fn published_diagram_keeps_the_colored_enclosure_and_white_gap() {
    let Some(corpus) = corpus_dir() else { return };
    let doc = open_pdf(&corpus, "world_models.pdf", TextAs::Text);
    let page = render_first_board(&doc, 1.0);
    // Poppler at 72 dpi. The enclosure is light violet and the space between panels is blank.
    let [r, g, b, _] = page.get_pixel(50, 96).0;
    assert!(r > 180 && b.saturating_sub(r) > 10 && b.saturating_sub(g) > 10, "diagram enclosure lost its violet fill");
    let [r, g, b, _] = page.get_pixel(210, 55).0;
    assert!(r > 245 && g > 245 && b > 245, "diagram panels no longer have a blank gap");
}
