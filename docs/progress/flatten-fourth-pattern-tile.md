# Transparency four patterns deep is flattened

The canvas draws up to four pattern tiles one inside another, and a pattern nested deeper in one color. Exports to files without transparency (PDF 1.3, PDF/X-1a and PDF/X-3, EPS and legacy `.ai`) looked for transparent art only three patterns deep, so art with opacity, a blending mode, see-through pixels or a colorize paint in the fourth tile was not flattened. They now look as deep as the canvas draws. Legacy `.ai` flattens images alone: by default it expands a pattern fill that paints a transparent image, so that the images in its tiles are flattened, and it writes other transparent art opaque, with a warning.

Expanding a pattern fill, for these files or with Object › Expand, places its tiles on the page, so the patterns in them are nested one level less. A pattern that the canvas draws in one color for its depth then drew its tiles. It now keeps that color, with its opacity and overprint. A pattern that holds one and stays a pattern fill becomes a copy with a swatch of its own, such as "Dots 2", which all the expanded shapes share.

Patterns that symbols and brushes inside tile art paint with are not changed.

Tests: `crates/engine/src/tests/legacy_ai.rs`.
