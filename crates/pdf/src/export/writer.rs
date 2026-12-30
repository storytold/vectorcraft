use super::entry::RgbInCmyk;
use super::exporter::{constant_mask, cover, to_path, writable, xf};
use super::{
    Affine, Arc, Archival, ColorOut, Compatibility, Document, Exporter, HashMap, HashSet, Image, Metadata, Node, PageSettings, PdfError, PdfVersion,
    Rect, Shape, Size, Standard, Surface, Vec2, find, krilla, rfind, write,
};
use crate::encrypt::{Lexer, Obj};
use crate::patch::Xref;

/// A PDF being written, shared by export and print: the file's configuration and metadata, then
/// its pages ([`Self::page`]), each drawn by an [`Exporter`].
pub(crate) struct Writer {
    pub pdf: write::Writer,
    /// The version `pdf` is written with: PDF 1.4 for a PDF 1.3 file ([`Self::pdf13`]).
    version: PdfVersion,
    /// How colours are written (the Output settings).
    pub out: Arc<ColorOut>,
    /// Groups blend in CMYK (a CMYK document's composite, or converting to CMYK; see
    /// `cmyk_blending`).
    cmyk: bool,
    /// Spot colours written with a Lab alternate, gathered from the exporters ([`Self::absorb`]).
    lab_spots: Vec<crate::lab_spot::LabSpot>,
    /// The document is CMYK, so its canvas mixes two spot inks of a gradient in CMYK
    /// ([`vectorcraft_doc::inks::shown_gradient`]).
    mixes_in_cmyk: bool,
    /// Spot colors written with an RGB alternate, gathered from the exporters ([`Self::absorb`]).
    rgb_spots: Vec<crate::rgb_spot::RgbSpot>,
    warnings: Vec<String>,
    /// RGB content of a CMYK document, gathered from the exporters ([`Self::absorb`]).
    rgb_in_cmyk: RgbInCmyk,
    /// A PDF 1.3 file ([`crate::PdfSettings::pdf13`]): flat, without page groups.
    pdf13: bool,
    /// The document's images the exporters wrote, by key, gathered from the exporters
    /// ([`Self::absorb`]): [`Self::finish`] finds the key of an image the writer couldn't decode.
    images: Vec<(String, Image)>,
    /// How many pages were drawn.
    pages: usize,
    /// The pages (counted from 0) whose only transparency is the soft masks of long paths. In a CMYK file
    /// they need a page group too, which is written around the art before those masks are known:
    /// [`Self::page`] adds each page it finds out about, and groups the ones already here
    /// ([`super::entry::grouping_masked_pages`]).
    pub masked_pages: HashSet<usize>,
    /// The links with a place in the structure tree ([`Self::tag_links`]).
    links: Vec<super::links::TaggedLink>,
}

/// What [`Writer::finish`] gives: the file, the warnings of its drawing, and the notes on the
/// output intent asked for ([`crate::ExportReport::setting_notes`]).
pub(crate) type Finished = (Vec<u8>, Vec<String>, Vec<String>);

/// One page as [`Writer::page`] draws it: the art placed in a drawing space ([`Self::place`]),
/// which [`Self::view`] maps onto the page.
pub(crate) struct Sheet<'a> {
    /// The page's size in its units.
    pub size: (f64, f64),
    /// The size of the page's unit in points (its `UserUnit`): a page in points has 1. A side is
    /// written at least 1 pt long.
    pub unit: f64,
    /// The TrimBox and BleedBox, in page space (y down from the top-left corner).
    pub trim: Rect,
    pub bleed: Rect,
    /// Drawing space → page space.
    pub view: Affine,
    /// The part of the drawing space that shows (a tile): art and marks are clipped to it.
    pub window: Option<Rect>,
    /// Document space → drawing space.
    pub place: Affine,
    /// Copies on the page: each one's move in drawing space from where [`Self::place`] puts the
    /// art. The art and the marks are drawn once per copy. Empty: one copy, not moved.
    pub copies: &'a [Vec2],
    /// The art drawn, in document space (the bleed box): what lies outside it is left out.
    pub area: Rect,
    /// Clip the art to [`Self::area`].
    pub clip: bool,
    /// Printer's marks, in drawing space.
    pub marks: Option<&'a Node>,
    /// Invert the page: paper black, ink clear (a film negative).
    pub negative: bool,
    /// The objects' URLs are written as links over them ([`super::links`]).
    pub links: bool,
}

impl Sheet<'_> {
    /// A box, in document space, around the parts of [`Self::area`] that the copies show on the page
    /// and in the window. `None`: no copy shows any of it, or a copy that shows none of it can still
    /// show art that reaches past it.
    fn shown(&self) -> Option<Rect> {
        let (w, h) = self.size;
        let least = 1.0 / self.unit;
        let paper = self.view.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, w.max(least), h.max(least)));
        let paper = self.window.map_or(paper, |r| r.intersect(paper));
        let moves = if self.copies.is_empty() { &[Vec2::ZERO][..] } else { self.copies };
        let mut shown: Option<Rect> = None;
        for m in moves {
            let part = self.place.inverse().transform_rect_bbox(paper - *m).intersect(self.area);
            if part.x0 < part.x1 && part.y0 < part.y1 {
                shown = Some(shown.map_or(part, |all| all.union(part)));
            } else if !self.clip {
                return None;
            }
        }
        shown
    }
}

impl Writer {
    /// A PDF with `set`'s version, standard, compression and colour output, and `doc`'s metadata
    /// and language under `title`, created at `created` (Unix seconds). With `cmyk`, transparency
    /// blends in CMYK (unless the colours are converted to RGB).
    pub(crate) fn new(doc: &Document, set: &crate::PdfSettings, title: &str, created: Option<i64>, cmyk: bool) -> Result<Self, PdfError> {
        let out = ColorOut::new(doc, set)?;
        let mut warnings = out.profile_notes.clone();
        // Tagged CMYK colours need the profile (PDF/A tags every colour). When CMYK colors are
        // DeviceCMYK (`device_cmyk`), the writer gets no CMYK profile.
        let tags_cmyk = out.tagged && !out.device_cmyk();
        let cmyk_profile = if tags_cmyk { out.cmyk_icc() } else { None };
        if tags_cmyk && cmyk_profile.is_none() {
            warnings.push(format!("the CMYK profile {} can't be embedded: CMYK colours are written untagged", out.cmyk_profile()));
        }
        let version = match set.compatibility {
            // PDF 1.3 files are written with the PDF 1.4 settings: flat, they use nothing newer.
            Compatibility::Pdf13 | Compatibility::Pdf14 => PdfVersion::Pdf14,
            Compatibility::Pdf15 => PdfVersion::Pdf15,
            Compatibility::Pdf16 => PdfVersion::Pdf16,
            Compatibility::Pdf17 => PdfVersion::Pdf17,
            Compatibility::Pdf20 => PdfVersion::Pdf20,
        };
        // `check` has refused the standards (and standard/version pairs) the writer can't produce.
        let archival = (set.standard == Standard::PdfA2b).then_some(Archival::A2_B);
        let configuration = write::configuration(version, archival)?;
        let settings = krilla::SerializeSettings {
            compress_content_streams: set.compression.compress_text,
            no_device_cs: out.tagged,
            cmyk_profile,
            configuration,
            // SVG glyphs, which krilla can't draw, are drawn as art where they sit (`glyph_text`):
            // as text they draw nothing, rather than their fonts' plain outlines over the art.
            render_svg_glyph_fn: |_, _, _, _, _| Some(()),
            ..Default::default()
        };

        // File Info normalization stays with the application.
        let info = &doc.metadata;
        let given = |s: &str| Some(s.trim()).filter(|s| !s.is_empty()).map(str::to_string);
        let metadata = Metadata {
            creator: "VectorCraft".into(),
            producer: "VectorCraft".into(),
            title: Some(title.to_owned()),
            authors: given(&info.author).into_iter().collect(),
            description: given(&info.description),
            keywords: info.keywords.clone(),
            created: created.map(date_time),
            modified: None,
        };
        // The document language (Document Setup) as the catalog's `Lang` and the XMP packet's
        // `dc:language` (ISO 32000-1, 14.9.2): its BCP 47 tag. A language without a tag writes
        // none rather than a guess.
        let language = vectorcraft_doc::setup::language_tag(&doc.setup.language).map(str::to_string);
        let pdf = write::Writer::new_with_language(settings, metadata, language);
        Ok(Self {
            pdf,
            version,
            cmyk: out.blends_cmyk(cmyk),
            out: Arc::new(out),
            lab_spots: vec![],
            mixes_in_cmyk: doc.color_mode == vectorcraft_doc::ColorMode::Cmyk,
            rgb_spots: vec![],
            warnings,
            rgb_in_cmyk: RgbInCmyk::default(),
            pdf13: set.pdf13(),
            images: vec![],
            pages: 0,
            masked_pages: HashSet::new(),
            links: vec![],
        })
    }

    /// Draw one page: the art of `ex`'s document placed as `sheet` says, then its marks.
    pub(crate) fn page(&mut self, ex: &mut Exporter, sheet: &Sheet) -> Result<(), PdfError> {
        let (w, h) = sheet.size;
        let least = 1.0 / sheet.unit;
        let size = Size::from_wh(w.max(least) as f32, h.max(least) as f32).ok_or_else(|| PdfError::BadSetting(format!("page size {w} × {h}")))?;
        let at = |b: Rect| krilla::geom::Rect::from_ltrb(b.x0 as f32, b.y0 as f32, b.x1 as f32, b.y1 as f32);
        let mut page = self.pdf.document_mut().start_page_with(PageSettings::new(size).with_trim_box(at(sheet.trim)).with_bleed_box(at(sheet.bleed)));
        let mut s = Surface::page(page.surface(), size.height());
        s.split_resources(ex.split_resources);
        let paper = Rect::new(0.0, 0.0, w, h);
        if sheet.negative {
            cover(&mut s, paper, 255, 1.0);
        }
        // `moves` holds each copy's move in drawing space; without copies, it holds one zero move.
        let moves = if sheet.copies.is_empty() { &[Vec2::ZERO][..] } else { sheet.copies };
        let place_at = |m: Vec2| if m == Vec2::ZERO { sheet.place } else { Affine::translate(m) * sheet.place };
        // A page whose art or marks would be placed beyond [`MAX_COORD`] is left blank.
        let fits = writable(&s, sheet.view, Rect::ZERO) && moves.iter().all(|m| writable(&s, sheet.view * place_at(*m), Rect::ZERO));
        s.push_transform(&xf(sheet.view));
        let window = sheet.window.and_then(|r| to_path(&s, &r.to_path(0.1)));
        if let Some(clip) = &window {
            s.push_clip_path(clip, &krilla::paint::FillRule::NonZero);
        }
        ex.page_unit = sheet.unit;
        ex.page_height = h;
        ex.shown = sheet.shown();
        let r = sheet.area;
        let links = if fits && sheet.links { ex.start_links(r, sheet.view * sheet.place) } else { Default::default() };
        // Page Isolated Blending / Page Knockout Group: the page content is one group (the PDF
        // writer has no page group attributes; a flat PDF 1.3 file has none). In CMYK, transparency
        // at the top of a page is put in a group of its own, whose blending space `cmyk_blending`
        // rewrites: non-isolated only when blending on the page reaches the paper, since some
        // readers (CoreGraphics) drop most of a page in a non-isolated group (#2156).
        let doc = ex.doc;
        let page_group = fits && !self.pdf13 && (doc.page_isolate || doc.page_knockout);
        // Each copy draws within an equal share of the symbol objects the export has left
        // ([`vectorcraft_doc::MAX_SYMBOL_NODES`]), so every copy leaves out the same instances.
        let limit = ex.symbol_limit;
        let share = limit.saturating_sub(ex.symbol_nodes) / moves.len() as u64;
        let index = self.pages;
        self.pages += 1;
        let groups_cmyk = fits && !self.pdf13 && self.cmyk && !page_group;
        let flattened = ex.flattened;
        let shows_transparency = fits && (groups_cmyk || flattened) && ex.shows_transparency(r, share);
        let cmyk_page_group = groups_cmyk && (shows_transparency || self.masked_pages.contains(&index));
        let isolated = page_group || (cmyk_page_group && !ex.blends_with_paper(r, share));
        // What the flattener leaves see-through, as overprints on plates and images with alpha, is written
        // live, so a page with some may hold masks too.
        ex.flattened = flattened && !shows_transparency;
        ex.masked = false;
        // The tiles of pattern fills are shared out in the same way, and each page has as much for them,
        // so that the sheets of a tiled artboard match.
        let (tile_work, mask_tile_work) = (ex.tile_work.left(), ex.mask_tile_work.left());
        let (tile_share, mask_tile_share) = (tile_work / moves.len(), mask_tile_work / moves.len());
        for m in moves {
            ex.symbol_limit = ex.symbol_nodes.saturating_add(share);
            ex.tile_work.give_back(tile_share);
            ex.period_cells = super::paint::PeriodCells::with_limit(tile_share);
            ex.mask_tile_work.give_back(mask_tile_share);
            let place = place_at(*m);
            let placed = place != Affine::IDENTITY;
            if placed {
                s.push_transform(&xf(place));
            }
            let clip = sheet.clip.then(|| to_path(&s, &r.to_path(0.1))).flatten();
            if let Some(clip) = &clip {
                s.push_clip_path(clip, &krilla::paint::FillRule::NonZero);
            }
            if isolated {
                s.push_isolated();
            } else if cmyk_page_group {
                let all = constant_mask(&mut s, r, 1.0);
                s.push_mask(all);
            }
            if fits {
                let shown = (sheet.view * place).inverse().transform_rect_bbox(paper);
                let finite = [shown.x0, shown.y0, shown.x1, shown.y1].iter().all(|v| v.is_finite());
                ex.paper = if finite && !sheet.clip { shown.union(r) } else { r };
                ex.page_xf = Affine::scale(sheet.unit) * sheet.view * place;
                ex.children(&mut s, &doc.layers, r);
            }
            if page_group || cmyk_page_group {
                s.pop();
            }
            if clip.is_some() {
                s.pop();
            }
            if placed {
                s.pop();
            }
        }
        ex.tile_work.give_back(tile_work);
        ex.mask_tile_work.give_back(mask_tile_work);
        ex.symbol_limit = limit;
        ex.flattened = flattened;
        if groups_cmyk && !cmyk_page_group && ex.masked {
            self.masked_pages.insert(index);
        }
        if fits && let Some(art) = sheet.marks {
            // The drawing space the page shows (the marks' area).
            let shown = sheet.view.inverse().transform_rect_bbox(paper);
            let shown = sheet.window.map_or(shown, |r| r.intersect(shown));
            let knockout = std::mem::replace(&mut ex.knockout, false);
            // Marks keep their inks: they aren't converted to the destination, except in a plain RGB
            // file. The page information is drawn as glyph shapes, like the other marks, not as text.
            let convert = std::mem::replace(&mut ex.convert, ex.plain_rgb);
            let outline = std::mem::replace(&mut ex.outline_text, true);
            // Nor is it in the structure tree: printer's marks are artifacts.
            let tagging = std::mem::take(&mut ex.tagging);
            ex.page_xf = Affine::scale(sheet.unit) * sheet.view;
            for m in moves {
                let moved = *m != Vec2::ZERO;
                if moved {
                    s.push_transform(&xf(Affine::translate(*m)));
                }
                ex.node(&mut s, art, shown - *m, true);
                if moved {
                    s.pop();
                }
            }
            (ex.knockout, ex.convert, ex.outline_text, ex.tagging) = (knockout, convert, outline, tagging);
        }
        if window.is_some() {
            s.pop();
        }
        s.pop();
        if sheet.negative {
            s.push_blend_mode(krilla::blend::BlendMode::Difference);
            cover(&mut s, paper, 255, 1.0);
            s.pop();
        }
        s.finish();
        if fits && sheet.links {
            ex.write_links(&mut page, links, self.version, &mut self.links);
        }
        page.finish();
        Ok(())
    }

    /// Take an exporter's warnings, Lab and RGB spot colors and images once its pages are drawn.
    pub(crate) fn absorb(&mut self, ex: Exporter) {
        let shortened = ex.shortened_inks.warnings(ex.long_inks.iter().map(String::as_str), "PDF");
        for w in ex.warnings.into_iter().chain(shortened) {
            if !self.warnings.contains(&w) {
                self.warnings.push(w);
            }
        }
        // A plain RGB file writes no CMYK for the warning to name.
        if !ex.plain_rgb {
            self.rgb_in_cmyk.merge(ex.rgb_in_cmyk);
        }
        for spot in ex.lab_spots {
            if !self.lab_spots.iter().any(|(n, _)| *n == spot.0) {
                self.lab_spots.push(spot);
            }
        }
        for spot in ex.rgb_spots {
            if !self.rgb_spots.iter().any(|(n, _)| *n == spot.0) {
                self.rgb_spots.push(spot);
            }
        }
        for (cache, image) in ex.images {
            if let (Some(key), Some(image)) = (cache.document_key(), image) {
                self.images.push((key.to_string(), image));
            }
        }
    }

    /// Give the file the structure tree of its links, when it is tagged and has some. Returns where
    /// they stand, in the tree's order, for [`crate::tags::finish`].
    pub(super) fn tag_links(&mut self) -> Vec<crate::tags::LinkTag> {
        if self.links.is_empty() {
            return vec![];
        }
        let (tree, tags) = super::links::tree(std::mem::take(&mut self.links));
        self.pdf.document_mut().set_tag_tree(tree);
        tags
    }

    /// The finished file (with the output intent and Trapped entries, and checked against its
    /// standard), the warnings of its drawing, and the notes on the output intent asked for
    /// ([`crate::ExportReport::setting_notes`]). PDF/X-1a spot colours keep their CMYK
    /// alternates. When the writer couldn't decode one of the images, its key is added to
    /// `left_out` ([`leaving_out_undecodable`]) and the writer's error is returned.
    pub(crate) fn finish(mut self, left_out: &mut HashSet<String>, display_doc_title: bool) -> Result<Finished, PdfError> {
        let images = std::mem::take(&mut self.images);
        let mut bytes = self.pdf.finish().map_err(|e| {
            if let write::WriteError::Serialization(k) = &e
                && let krilla::error::KrillaError::Image(failed, ..) = &**k
            {
                left_out.extend(images.iter().filter(|(_, image)| image == failed).map(|(key, _)| key.clone()));
            }
            PdfError::from(e)
        })?;
        if self.cmyk {
            let device = self.out.device_cmyk();
            let profile = (self.out.tagged && !device).then(|| vectorcraft_color::cms::icc_bytes(self.out.cmyk_profile()).ok()).flatten();
            let without = match (&profile, self.out.standard != Standard::PdfA2b) {
                _ if device => Without::AlwaysDeviceCmyk,
                (None, _) => Without::FirstCmyk,
                (Some(_), true) => Without::DeviceCmyk,
                (Some(_), false) => Without::Rgb,
            };
            cmyk_blending(&mut bytes, self.out.tagged, profile.as_deref(), without);
        }
        let lab = !self.lab_spots.is_empty() && !self.out.standard.cmyk_only();
        let bytes = if lab { crate::lab_spot::lab_alternates(bytes, &self.lab_spots, self.mixes_in_cmyk)? } else { bytes };
        let bytes =
            if self.rgb_spots.is_empty() { bytes } else { crate::rgb_spot::rgb_alternates(bytes, &self.rgb_spots, self.out.tagged, self.version)? };
        let bytes = if self.out.device_cmyk() { crate::gray_images::untagged(bytes, self.version)? } else { bytes };
        let (bytes, settings) = self.out.write_catalog(bytes, display_doc_title)?;
        self.warnings.extend(self.rgb_in_cmyk.warning());
        Ok((crate::pdfx::finish(bytes, self.out.standard, self.pdf13)?, self.warnings, settings))
    }
}

/// Make the transparency groups of `pdf` blend in CMYK. The PDF writer gives every group RGB as
/// its blending space (DeviceRGB, or sRGB when colours are `tagged`), so the group dictionaries
/// are rewritten in place to DeviceCMYK (or the CMYK profile's space), keeping their length so the
/// cross-reference offsets stay valid. Luminosity masks' groups, and those drawn only inside them
/// ([`mask_groups`]), keep RGB: mask luminance is that of screen colours, as on screen. Tagged
/// groups blend in the space of CMYK profile `profile` (the one that tags CMYK colours) when the
/// file has one; otherwise they blend as `without` says.
fn cmyk_blending(pdf: &mut [u8], tagged: bool, profile: Option<&[u8]>, without: Without) {
    let masks = mask_groups(pdf);
    let mut spaces = vec![("/CS/DeviceRGB".to_string(), "/CS/DeviceCMYK".to_string())];
    if tagged {
        let own = profile.and_then(|icc| crate::output::tagging_stream(pdf, &Xref::read(pdf)?, icc));
        spaces.extend(icc_spaces(pdf, own, without));
    }
    let mut from = 0;
    while let Some(at) = find(pdf, b"/Group<<", from).map(|i| i + b"/Group".len()) {
        let end = find(pdf, b">>", at).map_or(pdf.len(), |i| i + 2);
        let mask = pdf.get(..at).and_then(object_number).is_some_and(|n| masks.contains(&n));
        if let (false, Some(dict)) = (mask, pdf.get_mut(at..end)) {
            cmyk_group(dict, &spaces);
        }
        from = end;
    }
}

/// What tagged groups blend in when the file holds no space of the document's CMYK profile.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Without {
    /// The first ICC-based CMYK space of the file (the document's profile isn't known).
    FirstCmyk,
    /// DeviceCMYK when the file has an ICC-based CMYK space (images' own profiles), outside PDF/A.
    DeviceCmyk,
    /// The RGB space they have (PDF/A, which allows no DeviceCMYK next to images' own profiles).
    Rgb,
    /// DeviceCMYK, also when the file has no ICC-based CMYK space: CMYK colors are DeviceCMYK
    /// ([`crate::output::ColorOut::device_cmyk`]).
    AlwaysDeviceCmyk,
}

/// The ICC-based RGB colour spaces of `pdf`, each with the ICC-based CMYK one to blend in instead,
/// as group `/CS` entries (`/CS 3 0 R`): the one whose profile is stream `own`, else as `without`
/// says; none without a CMYK one.
fn icc_spaces(pdf: &[u8], own: Option<u32>, without: Without) -> Vec<(String, String)> {
    const ICC: &[u8] = b"[/ICCBased ";
    let (mut rgb, mut cmyk, mut own_cmyk) = (vec![], None, None);
    let mut from = 0;
    while let Some(at) = find(pdf, ICC, from) {
        from = at + ICC.len();
        let digits = pdf.get(from..).map_or(0, |r| r.iter().take_while(|b| b.is_ascii_digit()).count());
        let (Some(array), Some(stream)) = (pdf.get(..at).and_then(object_number), pdf.get(from..from + digits).and_then(number)) else {
            continue;
        };
        // The profile stream's dictionary says how many components it has.
        let Some(head) = find(pdf, format!("\n{stream} 0 obj").as_bytes(), 0) else { continue };
        let dict = pdf.get(head..find(pdf, b"stream", head).unwrap_or(pdf.len())).unwrap_or_default();
        if find(dict, b"/N 4", 0).is_some() {
            if own == Some(stream) {
                own_cmyk.get_or_insert(format!("/CS {array} 0 R"));
            }
            cmyk.get_or_insert(format!("/CS {array} 0 R"));
        } else if find(dict, b"/N 3", 0).is_some() {
            rgb.push(format!("/CS {array} 0 R"));
        }
    }
    let cmyk = own_cmyk.or_else(|| match without {
        Without::FirstCmyk => cmyk,
        Without::DeviceCmyk => cmyk.map(|_| "/CS/DeviceCMYK".to_string()),
        Without::Rgb => None,
        Without::AlwaysDeviceCmyk => Some("/CS/DeviceCMYK".to_string()),
    });
    let Some(cmyk) = cmyk else { return vec![] };
    rgb.into_iter().map(|r| (r, cmyk.clone())).collect()
}

/// Rewrite transparency group dictionary `dict` (`<<…>>`) to blend in the CMYK space of the first
/// of `spaces` (RGB `/CS` entry, CMYK one) it has, at the same length: leaving out the optional
/// `/Type/Group` makes room for the longer entry, spaces pad the rest.
fn cmyk_group(dict: &mut [u8], spaces: &[(String, String)]) {
    let Ok(text) = std::str::from_utf8(dict) else { return };
    if !(text.contains("/S/Transparency") && text.contains("/Type/Group")) {
        return;
    }
    let Some((rgb, cmyk)) = spaces.iter().find(|(rgb, _)| text.contains(rgb.as_str())) else { return };
    let body = text.replacen("/Type/Group", "", 1).replacen(rgb.as_str(), cmyk, 1);
    let body = body.strip_suffix(">>").unwrap_or(&body);
    let Some(pad) = dict.len().checked_sub(body.len() + 2) else { return };
    let new = format!("{body}{}>>", " ".repeat(pad));
    dict.copy_from_slice(new.as_bytes());
}

/// Object numbers of the groups luminosity soft masks draw, and of the forms, images and patterns that
/// only they draw, at any depth. The writer writes identical forms once: one that a page or an alpha
/// mask draws too is left out.
pub(crate) fn mask_groups(pdf: &[u8]) -> HashSet<u32> {
    let (mut inside, elsewhere) = mask_art(pdf);
    inside.retain(|n| !elsewhere.contains(n));
    inside.extend(luminosity_mask_groups(pdf).into_iter().map(|(_, n)| n));
    inside
}

/// Object numbers of what luminosity soft masks draw, their groups included, at any depth, and of what
/// is drawn elsewhere: identical art of a mask and of a page is in both.
pub(crate) fn mask_art(pdf: &[u8]) -> (HashSet<u32>, HashSet<u32>) {
    let masks: Vec<u32> = luminosity_mask_groups(pdf).into_iter().map(|(_, n)| n).collect();
    let draws = if masks.is_empty() { HashMap::new() } else { drawn_objects(pdf) };
    let reached = |mut next: Vec<u32>| {
        let mut seen = HashSet::new();
        while let Some(n) = next.pop() {
            if seen.insert(n) {
                next.extend(draws.get(&n).into_iter().flatten());
            }
        }
        seen
    };
    let inside = reached(masks);
    let elsewhere = reached(draws.iter().filter(|(n, _)| !inside.contains(n)).flat_map(|(_, drawn)| drawn).copied().collect());
    (inside, elsewhere)
}

/// The forms, images and patterns that each page, form and pattern of `pdf` names in its resources,
/// by object number.
fn drawn_objects(pdf: &[u8]) -> HashMap<u32, Vec<u32>> {
    let Some(xref) = Xref::read(pdf) else { return HashMap::new() };
    let objects: HashMap<u32, Obj> = xref
        .objects(pdf)
        .into_iter()
        .filter_map(|(n, at)| {
            let mut lexer = Lexer::at(pdf, at);
            (lexer.header()?.0 == n).then_some(())?;
            Some((n, lexer.object(0)?))
        })
        .collect();
    let drawn = |object: &Obj| {
        let resources = match object.get(b"Resources")? {
            Obj::Ref(n, _) => objects.get(n)?,
            direct => direct,
        };
        let named = [&b"XObject"[..], b"Pattern"].into_iter().filter_map(|kind| match resources.get(kind)? {
            Obj::Dict { entries, .. } => Some(entries),
            _ => None,
        });
        let numbers = named.flatten().filter_map(|(_, object)| match object {
            Obj::Ref(n, _) => Some(*n),
            _ => None,
        });
        Some(numbers.collect::<Vec<u32>>())
    };
    objects.iter().filter_map(|(n, object)| Some((*n, drawn(object)?))).collect()
}

/// Object numbers of the groups luminosity soft masks draw (`/G n 0 R` in their dictionaries), each with
/// where its digits start. The dictionaries are looked for in the values of the objects of the
/// cross-reference table: text like them in a string or in the data of a stream, such as the comment of a
/// JPEG image, is no mask.
pub(crate) fn luminosity_mask_groups(pdf: &[u8]) -> Vec<(usize, u32)> {
    let mut from = find(pdf, MASK_TYPE, 0);
    if from.is_none() {
        return vec![];
    }
    let Some(xref) = Xref::read(pdf) else { return written_mask_groups(pdf, 0, pdf.len()) };
    let mut starts: Vec<usize> = xref.objects(pdf).into_iter().map(|(_, at)| at).collect();
    starts.sort_unstable();
    let mut out = vec![];
    // Only objects that hold the text are read.
    while let Some(at) = from {
        let next = starts.partition_point(|start| *start <= at);
        if let Some(object) = next.checked_sub(1).and_then(|i| starts.get(i)).and_then(|start| crate::syntax::indirect(pdf, *start)) {
            let (start, end) = object.value_span;
            let refs = crate::syntax::ref_spans(pdf, start, end);
            out.extend(written_mask_groups(pdf, start, end).into_iter().filter(|(at, _)| refs.iter().any(|(from, ..)| from == at)));
        }
        from = starts.get(next).and_then(|start| find(pdf, MASK_TYPE, *start));
    }
    out
}

const MASK_TYPE: &[u8] = b"/Type/Mask";

/// What looks like a luminosity soft mask in `pdf[start..end]`, as [`luminosity_mask_groups`] gives it.
fn written_mask_groups(pdf: &[u8], start: usize, end: usize) -> Vec<(usize, u32)> {
    let pdf = pdf.get(..end).unwrap_or(pdf);
    let mut out = vec![];
    let mut from = start;
    while let Some(at) = find(pdf, MASK_TYPE, from) {
        let end = find(pdf, b">>", at).unwrap_or(pdf.len());
        let dict = &pdf[at..end];
        if find(dict, b"/S/Luminosity", 0).is_some()
            && let Some(g) = find(dict, b"/G ", 0)
        {
            let rest = &dict[g + 3..];
            out.extend(number(&rest[..rest.iter().take_while(|b| b.is_ascii_digit()).count()]).map(|n| (at + g + 3, n)));
        }
        from = end;
    }
    out
}

/// The number of the object whose dictionary `before` ends in (its last `n 0 obj` header).
fn object_number(before: &[u8]) -> Option<u32> {
    let at = rfind(before, b" 0 obj")?;
    let digits = before[..at].iter().rev().take_while(|b| b.is_ascii_digit()).count();
    number(&before[at - digits..at])
}

fn number(digits: &[u8]) -> Option<u32> {
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// Unix seconds (UTC) → krilla date.
pub(super) fn date_time(t: i64) -> krilla::metadata::DateTime {
    let [year, month, day, hour, minute, second] = vectorcraft_doc::metadata::civil(t);
    krilla::metadata::DateTime::new(year as u16)
        .month(month as u8)
        .day(day as u8)
        .hour(hour as u8)
        .minute(minute as u8)
        .second(second as u8)
        .utc_offset_hour(0)
        .utc_offset_minute(0)
}

#[cfg(test)]
mod tests {
    use super::{Without, cmyk_blending, icc_spaces};

    /// Groups drawn only inside a luminosity mask, by its forms or its patterns, keep RGB as the
    /// mask's own group does. One that the page draws too blends in CMYK.
    #[test]
    fn groups_inside_luminosity_masks_keep_rgb() {
        const GROUP: &str = "/Group<</Type/Group/S/Transparency/I true/CS/DeviceRGB>>";
        let form = |resources: &str| format!("<</Length 0/Type/XObject/Subtype/Form{resources}{GROUP}>>stream\n\nendstream");
        let objects = [
            "<</Type/Page/Resources 2 0 R>>".to_string(),
            "<</XObject<</x0 3 0 R>>/ExtGState<</g0<</SMask 4 0 R>>>>>>".to_string(),
            form(""), // 3: drawn by the page and in the mask
            "<</Type/Mask/S/Luminosity/G 5 0 R>>".to_string(),
            form("/Resources 6 0 R"), // 5: the mask's group
            "<</XObject<</x0 3 0 R/x1 7 0 R>>/Pattern<</p0 9 0 R>>>>".to_string(),
            form("/Resources<</XObject<</x0 8 0 R>>>>"), // 7: drawn in the mask
            form(""),                                    // 8: drawn by 7
            "<</Length 0/PatternType 1/Resources<</XObject<</x0 10 0 R>>>>>>stream\n\nendstream".to_string(),
            form(""), // 10: drawn by the mask's pattern
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut entries = String::from("0000000000 65535 f\r\n");
        for (i, object) in objects.iter().enumerate() {
            entries.push_str(&format!("{:010} 00000 n\r\n", pdf.len()));
            pdf.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).bytes());
        }
        let (at, size) = (pdf.len(), objects.len() + 1);
        pdf.extend(format!("xref\n0 {size}\n{entries}trailer\n<</Size {size}>>\nstartxref\n{at}\n%%EOF").bytes());
        cmyk_blending(&mut pdf, false, None, Without::AlwaysDeviceCmyk);
        let text = String::from_utf8(pdf).unwrap();
        let cmyk = |n: u32| {
            let object = text.split(&format!("\n{n} 0 obj\n")).nth(1).unwrap().split("endobj").next().unwrap();
            assert_ne!(object.contains("/CS/DeviceRGB"), object.contains("/CS/DeviceCMYK"), "{n}: {object}");
            object.contains("/CS/DeviceCMYK")
        };
        assert_eq!([3, 5, 7, 8, 10].map(cmyk), [true, false, false, false, false]);
    }

    /// Objects 1 to 3: an RGB ICC-based space (profile 4), then two CMYK ones (profiles 5, 6).
    const SPACES: &[u8] = b"%PDF-1.7\n1 0 obj\n[/ICCBased 4 0 R]\nendobj\n2 0 obj\n[/ICCBased 5 0 R]\nendobj\n3 0 obj\n[/ICCBased 6 0 R]\nendobj\n\
        4 0 obj\n<</N 3/Length 0>>stream\n\nendstream\nendobj\n5 0 obj\n<</N 4/Length 0>>stream\n\nendstream\nendobj\n\
        6 0 obj\n<</N 4/Length 0>>stream\n\nendstream\nendobj\n";

    #[test]
    fn groups_blend_in_the_documents_cmyk_space_else_device_cmyk() {
        let rgb = "/CS 1 0 R".to_string();
        // The space of the document's profile, wherever it is.
        for without in [Without::FirstCmyk, Without::DeviceCmyk, Without::Rgb] {
            assert_eq!(icc_spaces(SPACES, Some(6), without), [(rgb.clone(), "/CS 3 0 R".to_string())], "{without:?}");
        }
        // Without it, DeviceCMYK, or RGB where DeviceCMYK isn't allowed, rather than another
        // profile's space; the first CMYK space when the document's profile isn't known.
        assert_eq!(icc_spaces(SPACES, None, Without::DeviceCmyk), [(rgb.clone(), "/CS/DeviceCMYK".to_string())]);
        assert_eq!(icc_spaces(SPACES, None, Without::Rgb), []);
        assert_eq!(icc_spaces(SPACES, None, Without::FirstCmyk), [(rgb.clone(), "/CS 2 0 R".to_string())]);
        // CMYK colors written as DeviceCMYK: groups blend there, with or without a CMYK ICC space.
        assert_eq!(icc_spaces(SPACES, None, Without::AlwaysDeviceCmyk), [(rgb.clone(), "/CS/DeviceCMYK".to_string())]);
        let rgb_only = b"%PDF-1.7\n1 0 obj\n[/ICCBased 4 0 R]\nendobj\n4 0 obj\n<</N 3/Length 0>>stream\n\nendstream\nendobj\n";
        assert_eq!(icc_spaces(rgb_only, None, Without::DeviceCmyk), []);
        assert_eq!(icc_spaces(rgb_only, None, Without::AlwaysDeviceCmyk), [(rgb, "/CS/DeviceCMYK".to_string())]);
    }
}
