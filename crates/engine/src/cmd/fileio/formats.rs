use super::super::{place, unique_name};
use super::{
    Result, Session, TEMPLATE_FORMATS, UNSUPPORTED, Unsupported, Value, bad, bundles, cmx, dxf, dxfimport, eps, hpgl, in_order, json, load, metafile,
    native, pdf, screens, svg, text, unsupported,
};

pub use vectorcraft_engine_base::{DOC_EXTS, DOCX_EXTS, FormatOption, RTF_EXTS, TEXT_EXTS, extension};
use vectorcraft_text_import as text_import;

use super::reader::Reader;

/// A file format of VectorCraft, with what reads its files ([`Reader`]).
pub type Format = vectorcraft_engine_base::Format<Reader>;

pub(super) const ARTBOARD: FormatOption = FormatOption {
    name: "artboard",
    ty: "integer",
    default: "0",
    description: "0-based artboard to export (`artboards: [i]` or `range: \"n\"` naming one artboard work too)",
};

pub(super) const ARTBOARDS: FormatOption = FormatOption {
    name: "artboards",
    ty: "array",
    default: "null",
    description: "0-based artboards (PDF and AI: one page each, default all; SVG, and raster formats with useArtboards: one file each)",
};

pub(super) const RANGE: FormatOption = FormatOption {
    name: "range",
    ty: "string",
    default: "null",
    description: "1-based artboards such as \"1-3, 5\", or \"all\" (wins over artboards and artboard)",
};

const SCALE: FormatOption = FormatOption {
    name: "scale",
    ty: "number",
    default: "null",
    description: "pixels per point (0.01–64); without ppi or scale, uses the document's raster effects resolution",
};

const WIDTH: FormatOption = FormatOption {
    name: "width",
    ty: "number",
    default: "null",
    description: "the width of each file in pixels: each artboard, rect or art bounds gets its own scale (0.01–64 pixels per point, stored in the file except in GIF, WebP, JPEG XL and Targa); wins over height, ppi and scale",
};

const HEIGHT: FormatOption = FormatOption {
    name: "height",
    ty: "number",
    default: "null",
    description: "the height of each file in pixels, as width; wins over ppi and scale",
};

const QUALITY: FormatOption =
    FormatOption { name: "quality", ty: "integer", default: "90", description: "JPEG quality 0–100 (the JPEG Options dialog shows 0–10)" };

pub(super) const USE_ARTBOARDS: FormatOption = FormatOption {
    name: "useArtboards",
    ty: "boolean",
    default: "null",
    description: "true: every chosen artboard (default all), one file each named <file>-<artboard>.<ext> (PDF and AI: one page each); false: the bounds of the visible art",
};

const RECT: FormatOption = FormatOption {
    name: "rect",
    ty: "array",
    default: "null",
    description: "[x, y, width, height] in document points, y down: exports that area of the page (no artboard needed, the document is not changed); not with artboard, artboards, range or useArtboards",
};

const PPI: FormatOption = FormatOption {
    name: "ppi",
    ty: "number",
    default: "null",
    description: "resolution in pixels per inch (72 = one pixel per point; 150, 300…), stored in the file except in GIF, WebP, JPEG XL and Targa; wins over scale; without either, uses the document's raster effects resolution",
};

const BACKGROUND: FormatOption = FormatOption {
    name: "background",
    ty: "string",
    default: "\"transparent\"",
    description: "transparent, white, black or a colour such as \"#ff8800\" (JPEG: white when transparent); drawn under the finished art, so blend modes do not read it",
};

const ANTI_ALIAS: FormatOption = FormatOption {
    name: "antiAlias",
    ty: "string",
    default: "\"art\"",
    description: "none (hard pixel edges), art (smooth edges) or type (smooth, text snapped to whole pixels)",
};

const INTERLACED: FormatOption =
    FormatOption { name: "interlaced", ty: "boolean", default: "false", description: "Adam7 interlacing (the image builds up while it loads)" };

const COLOR_MODEL: FormatOption = FormatOption {
    name: "colorModel",
    ty: "string",
    default: "\"rgb\"",
    description: "rgb, cmyk (ink amounts in the working CMYK space: CMYK colours keep their inks) or gray",
};

const METHOD: FormatOption = FormatOption {
    name: "method",
    ty: "string",
    default: "\"baseline\"",
    description: "baseline (standard), optimized (smaller Huffman tables) or progressive (builds up in scans)",
};

const SCANS: FormatOption = FormatOption { name: "scans", ty: "integer", default: "3", description: "progressive scans, 3–5" };

const EMBED_ICC: FormatOption = FormatOption {
    name: "embedIcc",
    ty: "boolean",
    default: "true",
    description: "embed the colour profile: sRGB (RGB), the working CMYK space (CMYK) or gray with sRGB's tone curve; PNG: mark the file as sRGB (an sRGB chunk); WebP: the sRGB profile in an ICCP chunk",
};

const IMAGE_MAP: FormatOption = FormatOption {
    name: "imageMap",
    ty: "string",
    default: "\"none\"",
    description: "none, client (an HTML page with <map>, <stem>.html) or server (an NCSA <stem>.map): the areas of objects with a URL and an Image Map shape (attributes.set); javascript:, vbscript:, data: and file: URLs are left out with a warning",
};

const COLORS: FormatOption =
    FormatOption { name: "colors", ty: "integer", default: "256", description: "most palette entries, 2–256 (the transparent one included)" };

const REDUCTION: FormatOption = FormatOption {
    name: "reduction",
    ty: "string",
    default: "\"selective\"",
    description: "the palette: perceptual, selective (also keeps rarer colours, snaps near web colours), adaptive (most used), web (web-safe), blackWhite or gray; art with that many colours or fewer keeps them exactly",
};

const DITHER: FormatOption = FormatOption {
    name: "dither",
    ty: "string",
    default: "\"diffusion\"",
    description: "none, diffusion (Floyd–Steinberg), pattern (8×8 ordered) or noise",
};

const DITHER_AMOUNT: FormatOption = FormatOption { name: "ditherAmount", ty: "integer", default: "100", description: "dither strength 0–100" };

const TRANSPARENCY: FormatOption = FormatOption {
    name: "transparency",
    ty: "boolean",
    default: "true",
    description: "pixels under half opacity become one transparent entry (false: everything is blended over the matte)",
};

const TRANSPARENCY_DITHER: FormatOption = FormatOption {
    name: "transparencyDither",
    ty: "string",
    default: "\"none\"",
    description: "with transparency, how partly transparent pixels are split between the transparent entry and their color: none (cut at half opacity), diffusion, pattern (8×8 ordered) or noise",
};

const TRANSPARENCY_DITHER_AMOUNT: FormatOption = FormatOption {
    name: "transparencyDitherAmount",
    ty: "integer",
    default: "100",
    description: "the diffusion transparency dither's strength 0–100 (0 cuts at half opacity; more than 100 is refused)",
};

const MATTE: FormatOption = FormatOption {
    name: "matte",
    ty: "string",
    default: "\"white\"",
    description: "the colour partly transparent edges are blended over (\"#rrggbb\", white, black), or none (they keep their colour)",
};

const LOSSLESS: FormatOption = FormatOption {
    name: "lossless",
    ty: "boolean",
    default: "true",
    description: "lossless WebP (every pixel kept exactly); false writes lossy WebP at quality: a smaller file that loses some detail",
};

const WEBP_QUALITY: FormatOption = FormatOption {
    name: "quality",
    ty: "integer",
    default: "90",
    description: "lossy WebP quality 0–100 (with lossless false; higher keeps more detail in a larger file; more than 100 is refused)",
};

/// The options of the palette formats (PNG-8, GIF).
const PALETTE_OPTIONS: &[FormatOption] = &[
    ARTBOARD,
    ARTBOARDS,
    RANGE,
    USE_ARTBOARDS,
    RECT,
    PPI,
    SCALE,
    WIDTH,
    HEIGHT,
    BACKGROUND,
    ANTI_ALIAS,
    INTERLACED,
    COLORS,
    REDUCTION,
    DITHER,
    DITHER_AMOUNT,
    TRANSPARENCY,
    TRANSPARENCY_DITHER,
    TRANSPARENCY_DITHER_AMOUNT,
    MATTE,
];

const LZW: FormatOption = FormatOption { name: "lzw", ty: "boolean", default: "true", description: "LZW compression (lossless, smaller files)" };

const BYTE_ORDER: FormatOption = FormatOption {
    name: "byteOrder",
    ty: "string",
    default: "\"little\"",
    description: "the order of the bytes in the file's numbers: little (II, as on PCs) or big (MM)",
};

const TIFF_OPTIONS: &[FormatOption] =
    &[ARTBOARD, ARTBOARDS, RANGE, USE_ARTBOARDS, RECT, PPI, SCALE, WIDTH, HEIGHT, BACKGROUND, ANTI_ALIAS, COLOR_MODEL, LZW, BYTE_ORDER, EMBED_ICC];

const BMP_COLOR_MODEL: FormatOption =
    FormatOption { name: "colorModel", ty: "string", default: "\"rgb\"", description: "rgb or gray (greys at every depth)" };

const BMP_DEPTH: FormatOption = FormatOption {
    name: "depth",
    ty: "integer",
    default: "24",
    description: "bits per pixel: 1 (black and white), 4 or 8 (a palette by reduction and dither), 16, 24, or 32 (keeps transparency); the others are flattened on white",
};

const FILE_FORMAT: FormatOption = FormatOption {
    name: "fileFormat",
    ty: "string",
    default: "\"windows\"",
    description: "windows, or os2 (1, 4, 8 or 24 bits, uncompressed, rows bottom-up)",
};

const RLE: FormatOption =
    FormatOption { name: "rle", ty: "boolean", default: "false", description: "run-length encode a 4- or 8-bit windows bitmap (RLE4, RLE8)" };

const FLIP_ROWS: FormatOption = FormatOption {
    name: "flipRows",
    ty: "boolean",
    default: "false",
    description: "rows top-down (a negative height) instead of bottom-up; not with rle or os2",
};

const BMP_OPTIONS: &[FormatOption] = &[
    ARTBOARD,
    ARTBOARDS,
    RANGE,
    USE_ARTBOARDS,
    RECT,
    PPI,
    SCALE,
    WIDTH,
    HEIGHT,
    BACKGROUND,
    ANTI_ALIAS,
    BMP_COLOR_MODEL,
    BMP_DEPTH,
    FILE_FORMAT,
    RLE,
    FLIP_ROWS,
    REDUCTION,
    DITHER,
    DITHER_AMOUNT,
];

const TGA_COLOR_MODEL: FormatOption =
    FormatOption { name: "colorModel", ty: "string", default: "\"rgb\"", description: "rgb (true color) or gray (grayscale)" };

const TGA_DEPTH: FormatOption = FormatOption {
    name: "depth",
    ty: "integer",
    default: "24",
    description: "bits per pixel: with rgb 16 (one-bit alpha), 24 (flattened on white) or 32 (keeps transparency); with gray 8 (the default, flattened on white) or 16 (keeps transparency)",
};

const TGA_OPTIONS: &[FormatOption] =
    &[ARTBOARD, ARTBOARDS, RANGE, USE_ARTBOARDS, RECT, PPI, SCALE, WIDTH, HEIGHT, BACKGROUND, ANTI_ALIAS, TGA_COLOR_MODEL, TGA_DEPTH];

const PSD_LAYERS: FormatOption = FormatOption {
    name: "layers",
    ty: "boolean",
    default: "true",
    description: "write layers: each top-level layer a pixel layer with its opacity and blend mode (a background colour is a Background layer); a layer holding objects that blend with the layers below it becomes a group of those objects, each a layer with its blend mode, and pixel layers of the art between them; a warning names the art whose blend modes the layers can't keep; false: one flat image, on white where transparent. The user and object slices are written either way",
};

const MAX_EDITABILITY: FormatOption = FormatOption {
    name: "maxEditability",
    ty: "boolean",
    default: "false",
    description: "with layers: layers and sublayers become groups and every object a layer of its own, named as the Layers panel names it (text by its text); clipping, masked or knockout layers stay one layer, and so do groups, unless objects in them blend with the art below (see layers)",
};

const PRESERVE_TEXT: FormatOption = FormatOption {
    name: "preserveText",
    ty: "boolean",
    default: "false",
    description: "with layers: horizontal and vertical point type in solid colors, with left-to-right paragraphs that set only their alignment, without strokes, effects or an appearance of its own, becomes editable type layers (with their pixels); a layer holding such type becomes a group of its type layers and pixel layers of the art between them, unless other art in it has a blend mode that a layer of its own can't keep; refused with layers: false",
};

const PSD_HIDDEN_LAYERS: FormatOption = FormatOption {
    name: "hiddenLayers",
    ty: "boolean",
    default: "false",
    description: "with layers: hidden layers (and hidden objects) are written as hidden layers instead of left out",
};

const PSD_OPTIONS: &[FormatOption] = &[
    ARTBOARD,
    ARTBOARDS,
    RANGE,
    USE_ARTBOARDS,
    RECT,
    PPI,
    SCALE,
    WIDTH,
    HEIGHT,
    BACKGROUND,
    ANTI_ALIAS,
    COLOR_MODEL,
    PSD_LAYERS,
    PRESERVE_TEXT,
    MAX_EDITABILITY,
    PSD_HIDDEN_LAYERS,
    EMBED_ICC,
];

/// A format `document.open` reads but nothing writes yet.
const fn reader(
    id: &'static str,
    label: &'static str,
    extensions: &'static [&'static str],
    mime: &'static str,
    raster: bool,
    reader: Reader,
) -> Format {
    Format { id, label, extensions, mime, read: true, write: false, raster, options: &[], reader }
}

/// Text files, which File › Place sets as type and File › Open opens as a document of their text.
/// The `txt` row of [`FORMATS`] is what exports write.
pub(crate) static TEXT_FILE: Format = Format { id: "txt", ..text_import::text::FORMAT.with_reader(Reader::Source(place::read_txt)) };
/// RTF files, read as [`TEXT_FILE`] is.
pub(crate) static RTF_FILE: Format = Format { id: "rtf", ..text_import::rtf::FORMAT.with_reader(Reader::Source(place::read_rtf)) };
/// Word documents, read as [`TEXT_FILE`] is.
pub(crate) static DOCX_FILE: Format = Format { id: "docx", ..text_import::docx::FORMAT.with_reader(Reader::Source(place::read_docx)) };
/// Word 97-2003 documents, read as [`TEXT_FILE`] is.
pub(crate) static DOC_FILE: Format = Format { id: "doc", ..text_import::doc::FORMAT.with_reader(Reader::Source(place::read_doc)) };

/// The description of the built-in format `f`, for a crate that doesn't read files through it.
pub(crate) fn described(f: &Format) -> Option<&'static vectorcraft_engine_base::Format> {
    static ALL: std::sync::LazyLock<Vec<vectorcraft_engine_base::Format>> =
        std::sync::LazyLock::new(|| FORMATS.iter().map(|f| f.with_reader(())).collect());
    ALL.iter().find(|d| d.id == f.id)
}

/// A format that reads has a reader, and one that is only written has none.
const _: () = {
    let mut i = 0;
    while i < FORMATS.len() {
        assert!(FORMATS[i].read != matches!(FORMATS[i].reader, Reader::ExportOnly), "`read` and `reader` disagree");
        i += 1;
    }
};

/// Every format VectorCraft reads or writes. Append-only: new formats go at the end.
pub const FORMATS: &[Format] = &[
    Format {
        id: "vectorcraft",
        label: "VectorCraft",
        extensions: &[vectorcraft_format::EXTENSION, vectorcraft_format::LEGACY_EXTENSION],
        mime: "application/json",
        read: true,
        write: true,
        raster: false,
        options: native::OPTIONS,
        reader: Reader::Source(native::read),
    },
    Format {
        id: "svg",
        label: "SVG",
        extensions: &["svg"],
        mime: "image/svg+xml",
        read: true,
        write: true,
        raster: false,
        options: svg::OPTIONS,
        reader: Reader::Source(svg::read),
    },
    Format {
        id: "svgz",
        label: "SVG Compressed",
        extensions: &["svgz"],
        mime: "image/svg+xml",
        read: true,
        write: true,
        raster: false,
        options: svg::OPTIONS,
        reader: Reader::Source(svg::read),
    },
    Format {
        id: "pdf",
        label: "PDF",
        extensions: &["pdf"],
        mime: "application/pdf",
        read: true,
        write: true,
        raster: false,
        options: pdf::OPTIONS,
        reader: Reader::Excerpt(super::pdfimport::excerpt),
    },
    Format {
        id: "ai",
        label: "PDF-compatible .ai",
        extensions: &["ai"],
        mime: "application/pdf",
        read: true,
        // Save As writes it; exports write the same file.
        write: true,
        raster: false,
        options: native::AI_OPTIONS,
        reader: Reader::Excerpt(super::pdfimport::excerpt),
    },
    Format {
        id: "ait",
        label: "PDF-compatible .ait template",
        extensions: &["ait"],
        mime: "application/pdf",
        read: true,
        // Save as Template writes it, with the .ai file's options; exports don't.
        write: false,
        raster: false,
        options: native::AI_OPTIONS,
        reader: Reader::Excerpt(super::pdfimport::excerpt),
    },
    Format {
        id: "png",
        label: "PNG",
        extensions: &["png"],
        mime: "image/png",
        read: true,
        write: true,
        raster: true,
        options: &[ARTBOARD, ARTBOARDS, RANGE, USE_ARTBOARDS, RECT, PPI, SCALE, WIDTH, HEIGHT, BACKGROUND, ANTI_ALIAS, INTERLACED, EMBED_ICC],
        reader: Reader::Image(load::read_image),
    },
    Format {
        id: "jpg",
        label: "JPEG",
        extensions: &["jpg", "jpeg"],
        mime: "image/jpeg",
        read: true,
        write: true,
        raster: true,
        options: &[
            ARTBOARD,
            ARTBOARDS,
            RANGE,
            USE_ARTBOARDS,
            RECT,
            PPI,
            SCALE,
            WIDTH,
            HEIGHT,
            BACKGROUND,
            ANTI_ALIAS,
            QUALITY,
            COLOR_MODEL,
            METHOD,
            SCANS,
            EMBED_ICC,
            IMAGE_MAP,
        ],
        reader: Reader::Image(load::read_image),
    },
    Format {
        id: "gif",
        label: "GIF",
        extensions: &["gif"],
        mime: "image/gif",
        read: true,
        write: true,
        raster: true,
        options: PALETTE_OPTIONS,
        reader: Reader::Image(load::read_image),
    },
    Format {
        id: "webp",
        label: "WebP",
        extensions: &["webp"],
        mime: "image/webp",
        read: true,
        write: true,
        raster: true,
        options: &[
            ARTBOARD,
            ARTBOARDS,
            RANGE,
            USE_ARTBOARDS,
            RECT,
            PPI,
            SCALE,
            WIDTH,
            HEIGHT,
            BACKGROUND,
            ANTI_ALIAS,
            LOSSLESS,
            WEBP_QUALITY,
            EMBED_ICC,
        ],
        reader: Reader::Image(load::read_image),
    },
    Format {
        id: "tiff",
        label: "TIFF",
        extensions: &["tif", "tiff"],
        mime: "image/tiff",
        read: true,
        write: true,
        raster: true,
        options: TIFF_OPTIONS,
        reader: Reader::Image(super::tiffread::read),
    },
    Format {
        id: "bmp",
        label: "BMP",
        extensions: &["bmp"],
        mime: "image/bmp",
        read: true,
        write: true,
        raster: true,
        options: BMP_OPTIONS,
        reader: Reader::Image(in_order::read),
    },
    Format {
        id: "template",
        label: "VectorCraft Template",
        extensions: &["vctemplate"],
        mime: "application/json",
        read: true,
        write: true,
        raster: false,
        options: native::OPTIONS,
        reader: Reader::Source(native::read),
    },
    Format {
        id: "png8",
        label: "PNG-8",
        extensions: &["png"],
        mime: "image/png",
        read: false,
        write: true,
        raster: true,
        options: PALETTE_OPTIONS,
        reader: Reader::ExportOnly,
    },
    Format {
        id: "txt",
        label: "Text",
        extensions: TEXT_EXTS,
        mime: "text/plain",
        read: false,
        write: true,
        raster: false,
        options: text::OPTIONS,
        reader: Reader::ExportOnly,
    },
    Format {
        id: "dxf",
        label: "DXF",
        extensions: &["dxf"],
        mime: "image/vnd.dxf",
        read: true,
        write: true,
        raster: false,
        options: dxf::OPTIONS,
        reader: Reader::Source(dxfimport::read),
    },
    Format {
        id: "eps",
        label: "EPS",
        extensions: &["eps", "epsf"],
        mime: "application/postscript",
        read: true,
        write: true,
        raster: false,
        options: eps::OPTIONS,
        reader: Reader::Source(eps::read),
    },
    Format {
        id: "emf",
        label: "EMF",
        extensions: &["emf"],
        mime: "image/emf",
        read: true,
        write: true,
        raster: false,
        options: metafile::OPTIONS,
        reader: Reader::Source(metafile::read),
    },
    Format {
        id: "wmf",
        label: "WMF",
        extensions: &["wmf"],
        mime: "image/wmf",
        read: true,
        write: true,
        raster: false,
        options: metafile::OPTIONS,
        reader: Reader::Source(metafile::read),
    },
    // HP-GL/2 plot files, read by `vectorcraft_cad::hpgl` into paths and written as pen moves.
    Format {
        id: "hpgl",
        label: "HP-GL",
        extensions: &["plt", "hpgl", "hgl", "hpg"],
        mime: "application/vnd.hp-hpgl",
        read: true,
        write: true,
        raster: false,
        options: hpgl::OPTIONS,
        reader: Reader::Source(hpgl::read),
    },
    Format {
        id: "tga",
        label: "Targa",
        extensions: &["tga", "vda", "icb", "vst"],
        mime: "image/x-tga",
        read: true,
        write: true,
        raster: true,
        options: TGA_OPTIONS,
        reader: Reader::Image(in_order::read),
    },
    Format {
        id: "psd",
        label: "PSD",
        extensions: &["psd"],
        mime: "image/x-psd",
        read: true,
        write: true,
        raster: true,
        options: PSD_OPTIONS,
        reader: Reader::Source(super::load::read_psd),
    },
    // Affinity Photo's `.afphoto` opens by its content but isn't listed: Finder shouldn't offer a
    // vector app for a raster editor's documents.
    reader("affinity", "Affinity", &["af", "afdesign", "afpub"], "application/x-affinity", false, Reader::Source(bundles::read_affinity)),
    // The large document form of PSD: read like a PSD (its layers, or its merged image), never
    // written.
    reader("psb", "PSB", &["psb"], "image/x-psb", true, Reader::Source(super::load::read_psd)),
    // PostScript programs, read as EPS files are; Print to PostScript writes them, exports don't.
    reader("ps", "PostScript", &["ps"], "application/postscript", false, Reader::Source(eps::read)),
    // ZSoft PCX images, read by `pcxread` and stored as PNG; exports don't write them.
    reader("pcx", "PCX", &["pcx"], "image/x-pcx", true, Reader::Image(in_order::read)),
    // Pixar picture files, read by `pxrread` and stored as PNG; exports don't write them.
    reader("pxr", "Pixar", &["pxr"], "image/x-pixar", true, Reader::Image(in_order::read)),
    // JP2 and raw codestreams are decoded to PNG; JPX composition is not supported.
    reader("jpeg2000", "JPEG 2000", &["jpf", "jpx", "jp2", "j2k", "j2c", "jpc"], "image/jp2", true, Reader::Image(load::read_image)),
    // HEVC-coded HEIF still images, decoded to PNG; image sequences are not read.
    reader("heif", "HEIC/HEIF", &["heic", "heif"], "image/heic", true, Reader::Image(load::read_image)),
    // AV1-coded AVIF still images, decoded to PNG; an image sequence opens as its still image.
    reader("avif", "AVIF", &["avif"], "image/avif", true, Reader::Image(load::read_image)),
    // jxl-oxide reads a JPEG XL file's first frame, which is stored as PNG; exports write lossless files.
    Format {
        id: "jxl",
        label: "JPEG XL",
        extensions: &["jxl"],
        mime: "image/jxl",
        read: true,
        write: true,
        raster: true,
        options: &[ARTBOARD, ARTBOARDS, RANGE, USE_ARTBOARDS, RECT, PPI, SCALE, WIDTH, HEIGHT, BACKGROUND, ANTI_ALIAS],
        reader: Reader::Image(load::read_image),
    },
    // `.cdr` drawings of versions 1 to 27 (`WL` files, RIFF files from version 3, and the ZIP packages of 14 on), read by
    // `craft-cdr`; a `.cdt` template opens as a new untitled document. Exports don't write
    // them.
    reader("cdr", "CDR Drawing", &["cdr"], "application/vnd.corel-draw", false, Reader::Source(load::read_cdr)), // brand-ok: shared MIME type
    reader("cdt", "CDR Template", &["cdt"], "application/vnd.corel-draw", false, Reader::Source(load::read_cdr)), // brand-ok: shared MIME type
    // `.cmx` exchange files with 32-bit coordinates, read and written by `craft-cdr`: a page for
    // each chosen artboard, with the art's fills and strokes in their colors.
    Format {
        id: "cmx",
        label: "CMX",
        extensions: &["cmx"],
        mime: "image/x-cmx",
        read: true,
        write: true,
        raster: false,
        options: cmx::OPTIONS,
        reader: Reader::Source(load::read_cmx),
    },
    // QuickDraw pictures, read by `vectorcraft_metafile::import_pict_from` into paths, type and images,
    // and written by `vectorcraft_metafile::export` as version 2 pictures (`.pct`).
    Format {
        id: "pict",
        label: "PICT",
        extensions: &["pct", "pic", "pict"],
        mime: "image/x-pict",
        read: true,
        write: true,
        raster: false,
        options: metafile::OPTIONS,
        reader: Reader::Source(metafile::read_pict),
    },
    // Binary Computer Graphics Metafiles, read by `vectorcraft_metafile::import_cgm_from` into paths,
    // type and images.
    reader("cgm", "CGM", &["cgm"], "image/cgm", false, Reader::Source(metafile::read_cgm)),
    // Layered raster `.pcraft` documents, read by `pcraftread` as one image: the full-size
    // composite, the layers combined, or the preview with a note. Exports don't write them.
    reader("pcraft", "PCRAFT", &["pcraft"], "application/x-pcraft", true, Reader::Image(bundles::read_pcraft)),
    // FreeHand templates share the drawing format. Never written.
    reader(
        "freehand",
        "FreeHand",
        &["fh", "fh3", "fh4", "fh5", "fh7", "fh8", "fh9", "fh10", "fh11", "ft8", "ft9", "ft10", "ft11"],
        "application/x-freehand",
        false,
        Reader::Source(super::load::read_freehand),
    ),
    // DWG drawings, converted to DXF by craft-dwg (`vectorcraft_cad::dwg`) and read by the DXF
    // reader with the DXF import options; `.dws` drawing standards files are DWG drawings too.
    // Exports write the DXF writer's drawing, converted by craft-dwg, as versions 2000 to 2018,
    // to `.dwg` only: exporting to `dws` answers with the read-only hint.
    Format {
        id: "dwg",
        label: "DWG",
        extensions: &["dwg", "dws"],
        mime: "image/vnd.dwg",
        read: true,
        write: true,
        raster: false,
        options: dxf::DWG_OPTIONS,
        reader: Reader::Source(dxfimport::read),
    },
    // `.dwt` drawing templates, DWG drawings read as `dwg` is; a template opens as a new untitled
    // document. Exports don't write them.
    reader("dwt", "DWG Template", &["dwt"], "image/vnd.dwg", false, Reader::Source(dxfimport::read)),
];

/// Is `id` a format read as a DWG drawing: `dwg` (also `.dws` files) or a `dwt` template?
pub fn reads_as_dwg(id: &str) -> bool {
    matches!(id, "dwg" | "dwt")
}

/// Every extension `document.open` reads (the "All readable files" filter of open dialogs).
pub const OPEN_EXTS: &[&str] = &[
    "vectorcraft",
    "drawcraft",
    "svg",
    "svgz",
    "pdf",
    "ai",
    "ait",
    "png",
    "pns",
    "jpg",
    "jpeg",
    "jpe",
    "jfif",
    "jfi",
    "jif",
    "gif",
    "webp",
    "tif",
    "tiff",
    "bmp",
    "dib",
    "rle",
    "tga",
    "vda",
    "icb",
    "vst",
    "pcx",
    "pxr",
    "jpf",
    "jpx",
    "jp2",
    "j2k",
    "j2c",
    "jpc",
    "heic",
    "heif",
    "avif",
    "psd",
    "pdd",
    "psb",
    "jxl",
    "vctemplate",
    "dxf",
    "emf",
    "wmf",
    "pct",
    "pic",
    "pict",
    "cgm",
    "plt",
    "hpgl",
    "hgl",
    "hpg",
    "eps",
    "epsf",
    "ps",
    "af",
    "afdesign",
    "afpub",
    "cdr",
    "cdt",
    "cmx",
    "pcraft",
    "fh",
    "fh3",
    "fh4",
    "fh5",
    "fh7",
    "fh8",
    "fh9",
    "fh10",
    "fh11",
    "ft8",
    "ft9",
    "ft10",
    "ft11",
    "dwg",
    "dws",
    "dwt",
];

/// Extensions in [`OPEN_EXTS`] the packaging declares no type for: Photoshop documents belong to
/// raster editors, so Finder and file managers don't offer a vector app for them, and there is no
/// `.epsf`, `.ps`, Targa, PCX, Pixar, JPEG 2000, HEIC/HEIF, AVIF, JPEG XL, `.cdr` or `.cmx` type, nor one for the `.pns`, `.dib`, `.rle` and `.jpe`
/// names of PNG, BMP and JPEG files, or the JFIF names `.jfif`, `.jfi` and `.jif` of JPEG files
/// (File › Open and Place still read them all). On Linux the desktop entry's EPS and JPEG types
/// (shared-mime-info's) also cover `.epsf` and `.jpe`, so file managers offer VectorCraft for them.
/// The packaging declares no type for PICT pictures, CGM files or layered raster `.pcraft` documents
/// either.
pub const UNASSOCIATED_EXTS: &[&str] = &[
    "psd", "pdd", "psb", "epsf", "ps", "pns", "dib", "rle", "jpe", "jfif", "jfi", "jif", "tga", "vda", "icb", "vst", "pcx", "pxr", "jpf", "jpx",
    "jp2", "j2k", "j2c", "jpc", "heic", "heif", "avif", "jxl", "cdr", "cdt", "cmx", "pct", "pic", "pict", "cgm", "pcraft",
];

/// The extension that picks each format this build writes when exporting (the format's first; PNG-8
/// shares `.png` with PNG, so `.png` comes once), in [`FORMATS`] order.
pub fn export_extensions() -> Vec<&'static str> {
    export_extensions_in(Decoders::BUILT)
}

/// [`export_extensions`] in a build with `decoders`.
fn export_extensions_in(decoders: Decoders) -> Vec<&'static str> {
    let added = plugin_formats();
    let mut seen = std::collections::HashSet::new();
    let written = FORMATS.iter().chain(added.iter().copied()).filter(|f| writes_in(f, decoders));
    written.filter_map(|f| f.extensions.first().copied()).filter(|e| seen.insert(*e)).collect()
}

/// The Open and Place dialogs' Word filter: Word documents and Word 97-2003 documents.
const WORD_EXTS: &[&str] = &["docx", "doc"];

/// Text, RTF and Word files: File › Open makes a new document of their text, set as File › Place
/// sets it ([`TEXT_EXTS`], [`RTF_EXTS`], [`DOCX_EXTS`] and [`DOC_EXTS`]).
pub const TEXT_DOCUMENT_EXTS: &[&str] = &["txt", "rtf", "docx", "doc"];

/// The Open and Place dialogs' filters of text, RTF and Word files.
fn text_document_filters() -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
    [("Text", TEXT_EXTS), ("RTF", RTF_EXTS), ("Word", WORD_EXTS)].into_iter()
}

/// Every extension File → Place reads: [`OPEN_EXTS`], [`TEXT_EXTS`], [`RTF_EXTS`],
/// [`DOCX_EXTS`] and [`DOC_EXTS`].
pub const PLACE_EXTS: &[&str] = &[
    "vectorcraft",
    "drawcraft",
    "svg",
    "svgz",
    "pdf",
    "ai",
    "ait",
    "png",
    "pns",
    "jpg",
    "jpeg",
    "jpe",
    "jfif",
    "jfi",
    "jif",
    "gif",
    "webp",
    "tif",
    "tiff",
    "bmp",
    "dib",
    "rle",
    "tga",
    "vda",
    "icb",
    "vst",
    "pcx",
    "pxr",
    "jpf",
    "jpx",
    "jp2",
    "j2k",
    "j2c",
    "jpc",
    "heic",
    "heif",
    "avif",
    "psd",
    "pdd",
    "psb",
    "jxl",
    "vctemplate",
    "dxf",
    "emf",
    "wmf",
    "pct",
    "pic",
    "pict",
    "cgm",
    "plt",
    "hpgl",
    "hgl",
    "hpg",
    "eps",
    "epsf",
    "ps",
    "af",
    "afdesign",
    "afpub",
    "cdr",
    "cdt",
    "cmx",
    "pcraft",
    "fh",
    "fh3",
    "fh4",
    "fh5",
    "fh7",
    "fh8",
    "fh9",
    "fh10",
    "fh11",
    "ft8",
    "ft9",
    "ft10",
    "ft11",
    "dwg",
    "dws",
    "dwt",
    "txt",
    "rtf",
    "docx",
    "doc",
];

/// The extensions File › Open and Place read PNG, JPEG, BMP and Photoshop files by: the format's
/// own, then the other names its files have (`.pns`, `.jpe` and the JFIF names `.jfif`, `.jfi` and
/// `.jif`, `.dib` and `.rle`, `.pdd`). Exports write only the format's own extensions.
const READ_ALIASES: &[(&str, &[&str])] =
    &[("png", &["png", "pns"]), ("jpg", &["jpg", "jpeg", "jpe", "jfif", "jfi", "jif"]), ("bmp", &["bmp", "dib", "rle"]), ("psd", &["psd", "pdd"])];

/// The extensions File › Open and Place read format `f` by: its own, and for PNG, JPEG, BMP and
/// PSD those of [`READ_ALIASES`].
pub fn read_extensions(f: &Format) -> &'static [&'static str] {
    READ_ALIASES.iter().find(|(id, _)| *id == f.id).map_or(f.extensions, |(_, exts)| *exts)
}

/// The built-in readable format of extension `ext` (any case, leading dot allowed): [`format`]'s
/// when it reads, else the one [`READ_ALIASES`] gives it (`.dib` is BMP). Importer plug-ins are
/// not looked at ([`importer_formats`]).
/// DWG drawings and AVIF images are readable only in a build with their decoder ([`Decoders`]).
pub fn readable_format(ext: &str) -> Option<&'static Format> {
    readable_format_in(ext, Decoders::BUILT)
}

/// The built-in format a file of extension `ext` is taken for ([`super::load::detect`]): [`readable_format`]'s,
/// with DWG and AVIF also in a build without their decoder.
pub(crate) fn recognized_format(ext: &str) -> Option<&'static Format> {
    readable_format_in(ext, Decoders { dwg: true, avif: true })
}

/// The decoders that only some builds have.
#[derive(Clone, Copy)]
struct Decoders {
    /// DWG drawings ([`vectorcraft_cad::dwg::DECODES`]). A build without the decoder has no DWG writer either.
    dwg: bool,
    /// AVIF images ([`super::avifread::DECODES`]).
    avif: bool,
}

impl Decoders {
    /// The decoders of this build.
    const BUILT: Self = Self { dwg: vectorcraft_cad::dwg::DECODES, avif: super::avifread::DECODES };
}

/// [`readable_format`] in a build with `decoders`.
fn readable_format_in(ext: &str, decoders: Decoders) -> Option<&'static Format> {
    let k = ext.trim_start_matches('.').to_ascii_lowercase();
    builtin(&k)
        .filter(|f| reads_in(f, decoders))
        .or_else(|| READ_ALIASES.iter().find(|(_, exts)| exts.contains(&k.as_str())).and_then(|(id, _)| builtin(id)))
}

/// Whether format `f` reads in this build: DWG drawings and AVIF images only where their decoder is
/// built in.
pub(crate) fn reads(f: &Format) -> bool {
    reads_in(f, Decoders::BUILT)
}

/// Whether format `f` reads in a build with `decoders`.
fn reads_in(f: &Format, decoders: Decoders) -> bool {
    f.read && (decoders.dwg || !reads_as_dwg(f.id)) && (decoders.avif || f.id != "avif")
}

/// Whether this build writes format `f`: DWG drawings only where craft-dwg is built in.
pub(crate) fn writes(f: &Format) -> bool {
    writes_in(f, Decoders::BUILT)
}

/// Whether a build with `decoders` writes format `f`.
fn writes_in(f: &Format, decoders: Decoders) -> bool {
    f.write && (decoders.dwg || !reads_as_dwg(f.id))
}

/// Why this build can't write format `f`, which other builds write. `None` for a format it writes
/// and for one that no build writes.
pub fn unwritten_in_this_build(f: &Format) -> Option<String> {
    unwritten_in(f, Decoders::BUILT)
}

/// [`unwritten_in_this_build`] in a build with `decoders`.
fn unwritten_in(f: &Format, decoders: Decoders) -> Option<String> {
    (f.write && !writes_in(f, decoders)).then(|| format!("{} files can't be written in this build; save as DXF", f.label))
}

/// The built-in formats this build reads, in the order of [`FORMATS`].
pub fn read_formats() -> impl Iterator<Item = &'static Format> {
    FORMATS.iter().filter(|f| reads(f))
}

/// The built-in formats this build writes, in the order of [`FORMATS`].
pub fn written_formats() -> impl Iterator<Item = &'static Format> {
    FORMATS.iter().filter(|f| writes(f))
}

/// `exts` less `.dwg`, `.dws` and `.dwt` in a build without a DWG decoder, and less `.avif` in one
/// without an AVIF decoder.
fn listed_in(exts: &[&'static str], decoders: Decoders) -> Vec<&'static str> {
    exts.iter().copied().filter(|e| (decoders.dwg || !matches!(*e, "dwg" | "dws" | "dwt")) && (decoders.avif || *e != "avif")).collect()
}

/// The extensions File › Open reads as a document in this build: [`OPEN_EXTS`], less those whose
/// decoder is not built in ([`Decoders`]).
pub fn open_exts() -> &'static [&'static str] {
    static EXTS: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| listed_in(OPEN_EXTS, Decoders::BUILT));
    &EXTS
}

/// The extensions File › Place reads in this build: [`PLACE_EXTS`], less those whose decoder is not
/// built in ([`Decoders`]).
pub fn place_exts() -> &'static [&'static str] {
    static EXTS: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| listed_in(PLACE_EXTS, Decoders::BUILT));
    &EXTS
}

/// The readable format a file name's extension names ([`readable_format`]).
pub fn readable_format_for_name(name: &str) -> Option<&'static Format> {
    Some(extension(name)).filter(|e| !e.is_empty()).and_then(|e| readable_format(&e))
}

/// One filter of an open dialog: its name and the extensions it lists.
pub type DialogFilter = (&'static str, &'static [&'static str]);

/// One dialog filter per readable format, in the order of [`FORMATS`].
fn format_filters() -> impl Iterator<Item = DialogFilter> {
    format_filters_in(Decoders::BUILT)
}

/// [`format_filters`] in a build with `decoders`.
fn format_filters_in(decoders: Decoders) -> impl Iterator<Item = DialogFilter> {
    FORMATS.iter().filter(move |f| reads_in(f, decoders)).map(|f| (f.label, read_extensions(f)))
}

/// Whether a file named `name` can only be opened, by an importer plug-in: an installed importer lists
/// its extension, File › Place does not read that extension, and no installed importer that places
/// its files lists it ([`places_with_importer`]).
pub fn opens_with_importer(name: &str) -> bool {
    let ext = extension(name);
    !ext.is_empty()
        && !place_exts().contains(&ext.as_str())
        && !vectorcraft_plugins::import::for_extension(&ext).is_empty()
        && !places_with_importer(name)
}

/// Whether File › Place places a file named `name` with an importer plug-in when no built-in format
/// reads its content: no built-in format reads its extension, and an installed importer whose manifest
/// sets `place` lists it.
pub fn places_with_importer(name: &str) -> bool {
    let ext = extension(name);
    !ext.is_empty()
        && readable_format(&ext).is_none()
        && !place_exts().contains(&ext.as_str())
        && !vectorcraft_plugins::import::placing(&ext).is_empty()
}

/// Whether File › Open opens a file of extension `ext` (lower case) as something other than a
/// document: a plug-in (installed), a shortcut set, a script (checked), flattener, PDF, print,
/// perspective grid or export presets, composite fonts or Mojikumi sets (imported), a Libraries panel library, or a
/// swatch or graphic style library.
pub fn opens_as_other(ext: &str) -> bool {
    [
        crate::cmd::plugin::EXTS,
        crate::cmd::shortcutset::EXTS,
        crate::cmd::scripts::EXTS,
        crate::cmd::flatten::PRESET_EXTS,
        crate::cmd::pdfcmds::PRESET_EXTS,
        crate::cmd::printpresets::PRESET_EXTS,
        crate::cmd::perspgrid::PRESET_EXTS,
        screens::PRESET_FILE_EXTS,
        crate::cmd::compositefonts::EXTS,
        crate::cmd::mojikumi_sets::EXTS,
        crate::cmd::library::LIBRARY_EXTS,
        crate::cmd::swatchlib::LIBRARY_EXTS,
        std::slice::from_ref(&vectorcraft_doc::style_libs::STYLES_EXT),
    ]
    .iter()
    .any(|exts| exts.contains(&ext))
}

/// File › Open's extensions and filters for the installed importer plug-ins.
type ImporterPart = (&'static [&'static str], Vec<(&'static str, &'static [&'static str])>);

/// File › Open's part for the installed importer plug-ins ([`importer_open_part`]): the
/// extensions [`open_extensions`] gives, those of "All readable files", and the importers' filters.
type ImporterOpenPart = (&'static [&'static str], &'static [&'static str], Vec<(&'static str, &'static [&'static str])>);

/// File › Open's part for the installed importer plug-ins: the extensions of the documents it reads
/// ([`OPEN_EXTS`], then the importers' extensions in plug-in id order), those of "All readable
/// files" (the same, with [`TEXT_DOCUMENT_EXTS`] after [`OPEN_EXTS`]), and one filter per importer
/// that has extensions left, under its name. An importer's extensions leave out those a built-in
/// format reads, which File › Open reads with that format, those of text, RTF and Word files, which
/// File › Open reads as text, and those File › Open opens as something else ([`opens_as_other`]).
/// Made once for each set of installed plug-ins, so it lives as long as the dialogs that hold it.
fn importer_open_part() -> ImporterOpenPart {
    use vectorcraft_plugins::registry;
    static MADE: std::sync::Mutex<Option<(u64, ImporterOpenPart)>> = std::sync::Mutex::new(None);
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    let revision = registry::revision();
    if let Some((r, part)) = made.as_ref()
        && *r == revision
    {
        return part.clone();
    }
    let mut exts: Vec<&'static str> = open_exts().to_vec();
    let mut filters = Vec::new();
    for f in importer_formats() {
        let own: Vec<&'static str> =
            f.extensions.iter().copied().filter(|e| readable_format(e).is_none() && !TEXT_DOCUMENT_EXTS.contains(e) && !opens_as_other(e)).collect();
        if own.is_empty() {
            continue;
        }
        for &e in &own {
            if !exts.contains(&e) {
                exts.push(e);
            }
        }
        let own: &'static [&'static str] = if own.len() == f.extensions.len() { f.extensions } else { Box::leak(own.into_boxed_slice()) };
        filters.push((f.label, own));
    }
    let all: Vec<&'static str> = open_exts().iter().chain(TEXT_DOCUMENT_EXTS).chain(&exts[open_exts().len()..]).copied().collect();
    let exts: &'static [&'static str] = if exts.len() == open_exts().len() { open_exts() } else { Box::leak(exts.into_boxed_slice()) };
    let part = (exts, &*Box::leak(all.into_boxed_slice()), filters);
    *made = Some((revision, part.clone()));
    part
}

/// Every extension File › Open reads as a document: [`OPEN_EXTS`], then the extensions the
/// installed importer plug-ins list that no built-in format reads and that File › Open doesn't open
/// as something else ([`opens_as_other`]), in plug-in id order. Text, RTF and Word files
/// ([`TEXT_DOCUMENT_EXTS`]), which File › Open makes a document of, are not among them.
pub fn open_extensions() -> &'static [&'static str] {
    importer_open_part().0
}

/// The key that sorts format names in dialogs: alphabetically, ignoring letter case.
pub fn label_sort_key(label: &str) -> String {
    label.to_lowercase()
}

/// `filters` in the order dialogs list them: the VectorCraft format, then the others by name
/// ([`label_sort_key`]). Filters of one name keep their order.
pub(super) fn in_dialog_order(filters: impl IntoIterator<Item = DialogFilter>) -> Vec<DialogFilter> {
    let mut filters: Vec<DialogFilter> = filters.into_iter().collect();
    // By extension: a plug-in can take the format's name but not its extension.
    filters.sort_by_cached_key(|(label, exts)| (!exts.contains(&"vectorcraft"), label_sort_key(label)));
    filters
}

/// File › Open's filters ([`open_filters_with`]) for the files the engine opens.
pub fn open_filters() -> impl Iterator<Item = DialogFilter> {
    open_filters_with([])
}

/// File › Open's filters: "All readable files" first ([`open_extensions`] with
/// [`TEXT_DOCUMENT_EXTS`]), then VectorCraft, then the other documents by name: the readable
/// formats, text, RTF and Word (`.docx` and `.doc`) and one per importer plug-in (under its name,
/// with the extensions [`open_extensions`] takes from it). The files that are not documents follow
/// as a group of their own, by name: swatch and graphic style libraries (which open in their library
/// panels), Libraries panel libraries, flattener, PDF, print, perspective grid and export presets,
/// composite fonts and Mojikumi sets (imported), shortcut sets, scripts (checked without running them), plug-ins
/// (installed) and `others`, the ones only the caller opens.
pub fn open_filters_with(others: impl IntoIterator<Item = DialogFilter>) -> impl Iterator<Item = DialogFilter> {
    let (_, all, importers) = importer_open_part();
    std::iter::once(("All readable files", all))
        .chain(in_dialog_order(format_filters().chain(text_document_filters()).chain(importers)))
        .chain(in_dialog_order(other_open_filters().chain(others)))
}

/// [`open_filters`] without text, RTF and Word files and the importer plug-ins: "All readable files"
/// lists [`OPEN_EXTS`]. For open dialogs whose files the built-in readers read (New from Template,
/// Load Styles, a document picked for its swatches, symbols, brushes or graphic styles).
pub fn builtin_open_filters() -> impl Iterator<Item = DialogFilter> {
    std::iter::once(("All readable files", open_exts())).chain(in_dialog_order(format_filters())).chain(in_dialog_order(other_open_filters()))
}

/// The open-dialog filters of files that are not documents, unsorted: swatch and graphic style
/// libraries, Libraries panel libraries, presets (perspective grid presets among them), composite
/// fonts, Mojikumi sets, shortcut sets, scripts and plug-ins.
fn other_open_filters() -> impl Iterator<Item = DialogFilter> {
    std::iter::once(("Swatch libraries", crate::cmd::swatchlib::LIBRARY_EXTS))
        .chain(std::iter::once(("Graphic Style Libraries", std::slice::from_ref(&vectorcraft_doc::style_libs::STYLES_EXT))))
        .chain(std::iter::once(("Libraries", crate::cmd::library::LIBRARY_EXTS)))
        .chain(std::iter::once(("Flattener presets", crate::cmd::flatten::PRESET_EXTS)))
        .chain(std::iter::once(("PDF presets", crate::cmd::pdfcmds::PRESET_EXTS)))
        .chain(std::iter::once(("Print presets", crate::cmd::printpresets::PRESET_EXTS)))
        .chain(std::iter::once(("Perspective grid presets", crate::cmd::perspgrid::PRESET_EXTS)))
        .chain(std::iter::once(("Export presets", screens::PRESET_FILE_EXTS)))
        .chain(std::iter::once(("Composite fonts", crate::cmd::compositefonts::EXTS)))
        .chain(std::iter::once(("Mojikumi Set", crate::cmd::mojikumi_sets::EXTS)))
        .chain(std::iter::once(("Shortcut sets", crate::cmd::shortcutset::EXTS)))
        .chain(std::iter::once(("Scripts", crate::cmd::scripts::EXTS)))
        .chain(std::iter::once(("Plug-ins", crate::cmd::plugin::EXTS)))
}

/// Open-dialog filters for Swatch Libraries and Graphic Style Libraries Other Library… and Locate
/// Library…. The library formats come first so Linux file portals (which grey out files that don't
/// match the default filter) still list `.ase` and the other library extensions; then the same
/// filters as [`builtin_open_filters`], without a second filter of that label, so a document
/// can be picked for its swatches or graphic styles.
pub fn library_open_filters(
    library_label: &'static str,
    library_exts: &'static [&'static str],
) -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
    std::iter::once((library_label, library_exts)).chain(builtin_open_filters().filter(move |f| f.0 != library_label))
}

/// File → Place dialog filters: "All placeable files", then VectorCraft, then the other placeable
/// formats, text, RTF and Word (`.docx` and `.doc`) by name.
pub fn place_filters() -> impl Iterator<Item = DialogFilter> {
    std::iter::once(("All placeable files", place_exts())).chain(in_dialog_order(placeable_filters()))
}

/// One dialog filter per built-in format File › Place reads, text, RTF and Word among them, unsorted.
fn placeable_filters() -> impl Iterator<Item = DialogFilter> {
    format_filters().filter(|(_, exts)| exts.iter().all(|ext| PLACE_EXTS.contains(ext))).chain(text_document_filters())
}

/// File › Place's part for the installed importer plug-ins whose manifests set `place`: the
/// extensions of "All placeable files" ([`PLACE_EXTS`], then theirs in plug-in id order) and one
/// filter per such importer that has extensions left, under its name. An importer's extensions leave
/// out those a built-in format reads, which File › Place reads with that format. Made once for each
/// set of installed plug-ins, so it lives as long as the dialogs that hold it.
fn importer_place_part() -> ImporterPart {
    use vectorcraft_plugins::{import, registry};
    static MADE: std::sync::Mutex<Option<(u64, ImporterPart)>> = std::sync::Mutex::new(None);
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    let revision = registry::revision();
    if let Some((r, part)) = made.as_ref()
        && *r == revision
    {
        return part.clone();
    }
    let mut exts: Vec<&'static str> = place_exts().to_vec();
    let mut filters = Vec::new();
    for p in import::installed().into_iter().filter(|p| p.manifest().place) {
        let m = p.manifest();
        let own: Vec<&'static str> = m
            .extensions
            .iter()
            .filter(|e| readable_format(e).is_none() && !place_exts().contains(&e.as_str()))
            .map(|e| registry::intern(e))
            .collect();
        if own.is_empty() {
            continue;
        }
        for &e in &own {
            if !exts.contains(&e) {
                exts.push(e);
            }
        }
        let own: &'static [&'static str] = Box::leak(own.into_boxed_slice());
        filters.push((registry::intern(&m.name), own));
    }
    let exts: &'static [&'static str] = if exts.len() == place_exts().len() { place_exts() } else { Box::leak(exts.into_boxed_slice()) };
    let part = (exts, filters);
    *made = Some((revision, part.clone()));
    part
}

/// File › Place's own dialog filters: [`place_filters`], with the extensions of the installed
/// importer plug-ins that place their files in "All placeable files" and one filter per such
/// importer, under its name ([`places_with_importer`]) and sorted among the others. Pickers that
/// relink an image use [`place_filters`].
pub fn place_dialog_filters() -> impl Iterator<Item = DialogFilter> {
    let (all, importers) = importer_place_part();
    std::iter::once(("All placeable files", all)).chain(in_dialog_order(placeable_filters().chain(importers)))
}

/// A format by id or extension (any case, leading dot allowed; `jpeg` finds `jpg`): a built-in
/// one, else one a plug-in adds ([`plugin_formats`]), an exporter's before an importer's for an
/// extension both list. A built-in format keeps its extension, so an exporter or importer that
/// lists it too is found by its format id.
pub fn format(id_or_ext: &str) -> Option<&'static Format> {
    let k = id_or_ext.trim_start_matches('.').to_ascii_lowercase();
    builtin(&k).or_else(|| {
        let added = plugin_formats();
        let by_ext = |f: &&&Format| f.extensions.contains(&k.as_str());
        added
            .iter()
            .find(|f| f.id.eq_ignore_ascii_case(&k))
            .or_else(|| added.iter().filter(|f| f.write).find(by_ext))
            .or_else(|| added.iter().find(by_ext))
            .copied()
    })
}

/// A built-in format by id or extension (lower case, without the dot).
fn builtin(k: &str) -> Option<&'static Format> {
    FORMATS.iter().find(|f| f.id == k).or_else(|| FORMATS.iter().find(|f| f.extensions.contains(&k)))
}

/// The formats the installed exporter and importer plug-ins add ([`vectorcraft_plugins::export`],
/// [`vectorcraft_plugins::import`]), by plug-in id: an exporter's write only and an importer's read
/// only, with the plug-in's name as the label and its extensions. Each is made once for each
/// installation of its plug-in, its strings interned, so formats live as long as the catalogues
/// that hold them.
pub fn plugin_formats() -> Vec<&'static Format> {
    use vectorcraft_plugins::{Kind, export, registry};
    static MADE: std::sync::Mutex<Vec<(u64, &'static Format)>> = std::sync::Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    registry::list()
        .iter()
        .filter(|p| matches!(p.manifest().kind, Kind::Exporter | Kind::Importer))
        .map(|p| {
            if let Some((_, f)) = made.iter().find(|(serial, _)| *serial == p.serial()) {
                return *f;
            }
            let m = p.manifest();
            let extensions: Vec<&'static str> = m.extensions.iter().map(|e| registry::intern(e)).collect();
            let f: &'static Format = Box::leak(Box::new(Format {
                id: registry::intern(&export::format_id(&m.id)),
                label: registry::intern(&m.name),
                extensions: Box::leak(extensions.into_boxed_slice()),
                mime: "application/octet-stream",
                read: m.kind == Kind::Importer,
                write: m.kind == Kind::Exporter,
                raster: false,
                options: &[],
                reader: if m.kind == Kind::Importer { Reader::Plugin } else { Reader::ExportOnly },
            }));
            made.push((p.serial(), f));
            f
        })
        .collect()
}

/// The formats the installed importer plug-ins add ([`plugin_formats`] that read), by plug-in id.
pub fn importer_formats() -> Vec<&'static Format> {
    plugin_formats().into_iter().filter(|f| f.read).collect()
}

/// A file name or path without its folder and extension (`/a/Poster.svg` → `Poster`).
pub fn file_stem(name: &str) -> String {
    std::path::Path::new(name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| name.to_string())
}

/// A document title without the file extension it can end in: `Poster.svg` gives `Poster`, while
/// `project.v2` stays whole, because `v2` is not the extension of a format the app knows or of a
/// file that File › Open reads ([`OPEN_EXTS`], [`TEXT_DOCUMENT_EXTS`]). A format's id that is no
/// extension of it (`template`) stays too, as does `drafts/.svg`, whose last path component starts
/// with its only dot.
pub fn title_stem(title: &str) -> String {
    let known = |ext: &str| {
        let of_format = format(ext).map_or(&[][..], |f| f.extensions);
        of_format.iter().chain(OPEN_EXTS).chain(TEXT_DOCUMENT_EXTS).any(|e| e.eq_ignore_ascii_case(ext))
    };
    match title.rsplit_once('.') {
        Some((stem, ext)) if std::path::Path::new(title).extension().is_some() && known(ext) => stem.to_string(),
        _ => title.to_string(),
    }
}

/// The name a file takes from a document's `title`: its last path component without a known file
/// extension ([`title_stem`]), or with it when the title is `whole`, as one Data Recovery gave is.
/// `Untitled` for a title that names no file, such as an empty one or `/`.
pub fn title_file_stem(title: &str, whole: bool) -> String {
    match std::path::Path::new(title).file_name().and_then(|name| name.to_str()) {
        Some(name) if whole => name.to_string(),
        Some(name) => title_stem(name),
        None => "Untitled".into(),
    }
}

/// The name an imported preset `base` takes: `base` if `taken` doesn't claim it, else for a name
/// that ends in a space and a number ("Logo Package 2") the first free name with a higher number
/// ("Logo Package 3"), and for any other name the first free "base 2", "base 3"… ([`unique_name`]).
pub(crate) fn import_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    let numbered = base
        .rsplit_once(' ')
        .filter(|(stem, n)| !stem.trim().is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|(stem, n)| Some((stem, n.parse::<u64>().ok()?)));
    match numbered {
        Some((stem, n)) => {
            (n.saturating_add(1)..=u64::MAX).map(|i| format!("{stem} {i}")).find(|c| !taken(c)).unwrap_or_else(|| unique_name(base, &taken))
        }
        None => unique_name(base, taken),
    }
}

/// What a `format` export of `doc`, whose file is `path`, writes when it isn't `doc` itself: a
/// document that only has the Untitled-N name New gave it is titled after its file, as its tab is
/// (the title PDF, PNG and SVG metadata carry). A title of its own stays, and native files keep
/// the stored title.
pub fn has_own_title(doc: &vectorcraft_doc::Document) -> bool {
    is_own_title(doc.info_title())
}

/// Is `title` one a person or a file gave, not blank and not the Untitled-N name New gives?
pub(crate) fn is_own_title(title: &str) -> bool {
    !title.trim().is_empty() && !title.strip_prefix("Untitled-").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

pub fn titled_for_export(doc: &vectorcraft_doc::Document, path: Option<&str>, format: &str) -> Option<vectorcraft_doc::Document> {
    let path = path.filter(|_| !has_own_title(doc) && !matches!(format, "vectorcraft" | "template" | "ai"))?;
    let mut d = doc.clone();
    d.title = file_stem(path);
    // A File Info title that is no title of its own (blank, or an Untitled-N name) would hide it.
    d.metadata.title = None;
    Some(d)
}

/// The format a file name's extension names.
pub fn format_for_name(name: &str) -> Option<&'static Format> {
    Some(extension(name)).filter(|e| !e.is_empty()).and_then(|e| format(&e))
}

/// The format to write: `format` (an id or extension), else the path's extension, else PNG. For a
/// `.ait` template it returns an error that names `file.saveAsTemplate`, which writes it, and for a
/// format only other builds write the reason ([`unwritten_in_this_build`]).
pub fn writable_format(format_param: Option<&str>, path: Option<&str>) -> std::result::Result<&'static Format, String> {
    // Formats that can't be written say what to use instead.
    let unknown = |what: String, key: &str| unsupported(key).map_or(what, |u| u.hint.to_string());
    // A read-only kind of file read under a written format's id (`.dws` is read as `dwg`), named by
    // the format or by the path the file would be written to.
    let path_ext = path.map(extension).filter(|e| !e.is_empty());
    if let Some(hint) = format_param.into_iter().chain(path_ext.as_deref()).find_map(super::dxf::read_only_hint) {
        return Err(hint.to_string());
    }
    let f = match (format_param, path.map(extension).filter(|e| !e.is_empty())) {
        (Some(f), _) => format(f).ok_or_else(|| unknown(format!("unknown format `{f}` (see document.formats)"), f))?,
        (None, Some(e)) => format(&e).ok_or_else(|| unknown(format!("unknown extension `.{e}`: pass `format` (see document.formats)"), &e))?,
        (None, None) => format("png").ok_or("no PNG encoder")?,
    };
    if writes(f) {
        Ok(f)
    } else if let Some(refusal) = unwritten_in_this_build(f) {
        Err(refusal)
    } else if TEMPLATE_FORMATS.contains(&f.id) {
        Err(format!("{} files are written by file.saveAsTemplate", f.label))
    } else if let Some(hint) = super::dxf::write_hint(f.id) {
        Err(hint.to_string())
    } else {
        Err(format!("{} files can be opened but not written (see document.formats)", f.label))
    }
}

/// [`writable_format`] for the command `cmd`. A path written as the path of a folder is an error before its
/// extension is looked at.
pub(super) fn writable(cmd: &str, format_param: Option<&str>, path: Option<&str>) -> Result<&'static Format> {
    path.map_or(Ok(()), super::refuse_folder_path)?;
    writable_format(format_param, path).map_err(|e| bad(cmd, e))
}

/// `document.formats`.
pub(super) fn formats(_: &mut Session, _: &Value) -> Result<Value> {
    Ok(formats_in(Decoders::BUILT, open_extensions()))
}

/// What `document.formats` answers in a build with `decoders` whose File › Open reads `open_extensions`.
fn formats_in(decoders: Decoders, open_extensions: &[&str]) -> Value {
    let added = plugin_formats();
    let all = || FORMATS.iter().chain(added.iter().copied());
    let ids = |pick: fn(&Format, Decoders) -> bool| all().filter(|f| pick(f, decoders)).map(|f| f.id).collect::<Vec<_>>();
    let listed = |f: &Format| {
        let mut v = f.to_json();
        v["read"] = json!(reads_in(f, decoders));
        v["write"] = json!(writes_in(f, decoders));
        if let Some(id) = vectorcraft_plugins::export::plugin_id(f.id) {
            v["plugin"] = json!(id);
            if vectorcraft_plugins::import::by_format(f.id).is_some_and(|p| p.manifest().place) {
                v["place"] = json!(true);
            }
        }
        v
    };
    json!({
        "formats": all().map(listed).collect::<Vec<_>>(),
        "readable": ids(reads_in),
        "writable": ids(writes_in),
        "openExtensions": open_extensions,
        "unsupported": UNSUPPORTED.iter().map(Unsupported::to_json).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod title_tests {
    use super::*;

    /// A title loses the extension of any file that File › Open reads, those that no format lists as
    /// its own (`.jfif`, `.rtf`) included, and any folder, and keeps every other part with a dot.
    #[test]
    fn a_title_loses_only_a_known_file_extension_and_its_folder() {
        let rows = [
            ("project.v2", false, "project.v2"),
            ("Poster.SVG", false, "Poster"),
            ("photo.jfif", false, "photo"),
            ("letter.rtf", false, "letter"),
            ("art/project.v2", false, "project.v2"),
            ("card.template", false, "card.template"),
            ("logo.svg", true, "logo.svg"),
            ("", false, "Untitled"),
            ("/", true, "Untitled"),
        ];
        for (title, whole, stem) in rows {
            assert_eq!(title_file_stem(title, whole), stem, "{title}, whole: {whole}");
        }
    }
}

#[cfg(test)]
mod decoder_listing_tests {
    use super::*;

    const ALL: Decoders = Decoders { dwg: true, avif: true };

    /// A build with every decoder lists `ext`; one with `without` lists none of `gone`, and every
    /// other extension.
    fn listed_only_with_its_decoder(ext: &'static str, without: Decoders, gone: &[&'static str]) {
        assert_eq!(readable_format_in(ext, ALL).map(|f| f.id), Some(ext));
        assert_eq!(listed_in(OPEN_EXTS, ALL), OPEN_EXTS);
        assert_eq!(listed_in(PLACE_EXTS, ALL), PLACE_EXTS);
        assert!(format_filters_in(ALL).any(|(_, exts)| exts.contains(&ext)));
        for e in gone {
            assert!(readable_format_in(e, without).is_none(), ".{e} is not readable");
            assert!(!listed_in(OPEN_EXTS, without).contains(e), "File › Open does not list .{e}");
            assert!(!listed_in(PLACE_EXTS, without).contains(e), "File › Place does not list .{e}");
            assert!(format_filters_in(without).all(|(_, exts)| !exts.contains(e)), "no filter lists .{e}");
        }
        assert_eq!(listed_in(OPEN_EXTS, without).len(), OPEN_EXTS.len() - gone.len(), "every other extension stays");
    }

    #[test]
    fn dwg_is_listed_only_in_a_build_that_decodes_it() {
        // Without a decoder, nothing offers DWG drawings, standards files or templates.
        let without = Decoders { dwg: false, avif: true };
        listed_only_with_its_decoder("dwg", without, &["dwg", "dws", "dwt"]);
        assert!(readable_format_in("dxf", without).is_some(), "DXF still is");
        // This build lists DWG exactly when it decodes it.
        let dwg = vectorcraft_cad::dwg::DECODES;
        assert_eq!(open_exts().contains(&"dwg"), dwg);
        assert_eq!(place_exts().contains(&"dwg"), dwg);
        assert_eq!(readable_format("dwg").is_some(), dwg);
    }

    #[test]
    fn dwg_is_offered_for_writing_only_in_a_build_that_reads_it() {
        let without = Decoders { dwg: false, avif: true };
        for (decoders, dwg) in [(ALL, true), (without, false)] {
            let listed = formats_in(decoders, &listed_in(OPEN_EXTS, decoders));
            let names = |key: &str| listed[key].as_array().unwrap().iter().any(|id| id == "dwg");
            assert_eq!([names("readable"), names("writable"), names("openExtensions")], [dwg; 3], "document.formats lists");
            let row = listed["formats"].as_array().unwrap().iter().find(|f| f["id"] == "dwg").unwrap();
            assert_eq!((&row["read"], &row["write"]), (&json!(dwg), &json!(dwg)), "the format's own row");
            assert_eq!(export_extensions_in(decoders).contains(&"dwg"), dwg);
        }
        // Nothing else depends on the DWG converter, and an AVIF decoder has no bearing on writing.
        let written = |decoders| FORMATS.iter().filter(|f| writes_in(f, decoders)).map(|f| f.id).collect::<Vec<_>>();
        let mut others = written(ALL);
        others.retain(|id| *id != "dwg");
        assert_eq!(written(without), others);
        assert_eq!(written(Decoders { dwg: true, avif: false }), written(ALL));
        // The export dialogs refuse DWG by name there, and nothing else.
        let refused = |decoders| FORMATS.iter().filter(|f| unwritten_in(f, decoders).is_some()).map(|f| f.id).collect::<Vec<_>>();
        assert_eq!((refused(ALL), refused(without)), (vec![], vec!["dwg"]));
        // This build offers DWG exactly when it has the converter.
        assert_eq!(written_formats().any(|f| f.id == "dwg"), vectorcraft_cad::dwg::DECODES);
        // An export that names DWG, by format or by path, is refused in the other builds, with what to save instead.
        let dwg = format("dwg").unwrap();
        assert!(unwritten_in(dwg, without).unwrap().contains("DXF"));
        let asked = unwritten_in_this_build(dwg).map_or(Ok("dwg"), Err);
        assert_eq!(writable_format(Some("dwg"), None).map(|f| f.id), asked);
        assert_eq!(writable_format(None, Some("plan.dwg")).map(|f| f.id), asked);
    }

    #[test]
    fn avif_is_listed_only_in_a_build_that_decodes_it() {
        listed_only_with_its_decoder("avif", Decoders { dwg: true, avif: false }, &["avif"]);
        let avif = super::super::avifread::DECODES;
        assert_eq!(open_exts().contains(&"avif"), avif);
        assert_eq!(place_exts().contains(&"avif"), avif);
        assert_eq!(readable_format("avif").is_some(), avif);
        assert_eq!(read_formats().any(|f| f.id == "avif"), avif);
        assert_eq!(recognized_format("avif").map(|f| f.id), Some("avif"), "a file is still recognized, and refused with a message");
    }
}
