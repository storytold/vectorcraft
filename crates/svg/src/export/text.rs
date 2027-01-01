use super::nodes::OutlineScale;
use super::output::{xml_attr_escape, xml_text, xml_text_char};
use super::{
    Affine, AppearanceItem, Arc, BTreeMap, BTreeSet, BezPath, BlendMode, CharStyle, FillRule, FontDb, FontFace, GradientKind, HashMap, ImageTag,
    Justify, Node, NodeId, NodeKind, Paint, PathData, Props, Rect, StrokeAlign, StrokeSpace, Styling, TextKind, TextObject, Writer, base64_encode,
    css, css_string, fmt_num,
};

use std::borrow::Cow;

use crate::import::FACE;
use vectorcraft_text::DecorationMetrics;

mod own_paint;

/// The warning for type that is outlined because a reader would draw its characters in another order or shape.
const BIDI_OUTLINE_WARNING: &str = "bidirectional text is outlined to preserve shaping and visual order";

/// `chars` (sorted) as a CSS `unicode-range` (`U+41-5A,U+61`).
fn unicode_range(chars: &BTreeSet<char>) -> String {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for c in chars.iter().map(|c| u32::from(*c)) {
        match runs.last_mut() {
            Some((_, end)) if c == *end + 1 => *end = c,
            _ => runs.push((c, c)),
        }
    }
    let one = |(a, b): (u32, u32)| if a == b { format!("U+{a:X}") } else { format!("U+{a:X}-{b:X}") };
    runs.into_iter().map(one).collect::<Vec<_>>().join(",")
}

/// A font type names: its family, style, version and Variable Font settings, their values as bits, and
/// the id of the font only the document carries that draws it ([`CarriedFace`]).
pub(super) type FaceKey = (String, String, Option<String>, Vec<(String, u64)>, Option<u32>);

/// A family and style of a type object, and the font only the document carries that draws them
/// ([`vectorcraft_doc::FileFonts`]).
pub(super) type CarriedFace = (String, String, Arc<FontFace>);

/// The families and styles of `t` that fonts only the document carries draw.
fn carried_faces(db: &FontDb, t: &TextObject) -> Vec<CarriedFace> {
    let mut out: Vec<CarriedFace> = Vec::new();
    for (r, face) in t.runs.iter().zip(db.file_faces(t)) {
        let (family, style) = (&r.style.font_family, &r.style.font_style);
        if let Some(face) = face
            && !out.iter().any(|(f, s, _)| f == family && s == style)
        {
            out.push((family.clone(), style.clone(), face));
        }
    }
    out
}

/// Why the fonts embedded in a file don't hold one its type uses.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LeftOut {
    /// The font's license doesn't allow embedding.
    License,
    /// The font can only be embedded whole, and [`crate::ExportOptions::may_embed_whole`] refuses it.
    Refused,
}

/// The characters type uses from one face, under one `@font-face` description: the first family
/// the type names ([`css::FaceNames::first`]) and the weight, italic and width its style asks for.
pub(super) struct FontUse {
    family: String,
    weight: u16,
    italic: bool,
    /// The `font-stretch` percentage ([`css::font_stretch`]), as bits; `None` for the normal width.
    stretch: Option<u64>,
    face: Arc<FontFace>,
    /// The characters written in the face.
    chars: BTreeSet<char>,
    /// The characters the face composes those from ([`FontFace::composed_in_cluster`]).
    composed: BTreeSet<char>,
    /// Both, in the type that may use the face's layout features: all but `unshaped`.
    shaped: BTreeSet<char>,
    /// Those of complex scripts ([`own_paint::is_complex`]) in paragraphs that a Standard composer
    /// sets, without the face's layout features.
    unshaped: BTreeSet<char>,
}

/// What tells a [`FontUse`] from the others: its font's id, weight, italic, width and family, without
/// the family's case ([`css::folded_family`]).
pub(super) type FontPlace = (u32, u16, bool, Option<u64>, String);

impl Writer<'_> {
    /// How the face of character style `st` is named, looked up once for each font. The warning
    /// for a face that viewers can take another for is given unless the file embeds the fonts, whose
    /// `@font-face` rules then name each face apart from the others ([`Self::name_apart`]).
    fn face_names(&mut self, st: &CharStyle) -> Arc<css::FaceNames> {
        let axes = st.font_axes.iter().map(|(tag, v)| (tag.clone(), v.to_bits())).collect();
        let carried =
            self.carried.iter().find(|(family, style, _)| *family == st.font_family && *style == st.font_style).map(|(.., face)| face.clone());
        let id = carried.as_ref().map(|face| face.id());
        let key: FaceKey = (st.font_family.clone(), st.font_style.clone(), st.font_version.clone(), axes, id);
        let names = match self.face_names.get(&key) {
            Some(names) => names.clone(),
            None => {
                let mut names = carried.map_or_else(|| css::FaceNames::of(st), |face| css::FaceNames::drawn_in(st, Some(face)));
                if self.opts.embed_fonts && !self.tiny() {
                    self.name_apart(&mut names, st);
                }
                let names = Arc::new(names);
                self.face_names.insert(key, names.clone());
                names
            }
        };
        if let Some(warning) = names.warning.as_deref().filter(|_| !self.opts.embed_fonts || self.tiny()) {
            self.warn(warning);
        }
        names
    }

    /// Give `names`, the names of the face of style `st`, a family of its own in the file when
    /// another embedded font already has its family, weight, slant and width: a reader draws type
    /// in the font of the one `@font-face` rule that fits
    /// (<https://www.w3.org/TR/css-fonts-4/#font-style-matching>).
    ///
    /// The name leads to no installed font of another family, which a reader would take the type for where
    /// the file's font isn't used. A face's own full name can read the same.
    fn name_apart(&self, names: &mut css::FaceNames, st: &CharStyle) {
        let taken = |first: &str| self.face_names.values().any(|other| other.clashes(names, first));
        if !taken(names.first()) {
            return;
        }
        let db = FontDb::global();
        let family = db.canonical(&st.font_family, "").0;
        let elsewhere = |name: &str| db.has_family(name) && !db.canonical(name, "").0.eq_ignore_ascii_case(&family);
        let named = format!("{} {}", st.font_family, st.font_style);
        let mut own = named.clone();
        let mut n = self.face_names.len();
        while taken(&own) || elsewhere(&own) {
            n += 1;
            own = format!("{named} {n}");
        }
        names.go_by(own);
    }

    /// The `<text>`/`<tspan>` properties of a character style. `space`: the text's layout bounds
    /// and the map from text space to user space, which character gradients resolve against
    /// (as on the canvas). `lines`: how the canvas draws the underline and strikethrough.
    fn char_props(&mut self, st: &CharStyle, space: (Rect, Affine), lines: Option<DecorationMetrics>, separate: bool) -> Props {
        let decimals = self.decimals;
        // Only presentation attributes take a bare number (in user units). Written as CSS, a
        // length needs its unit, a user unit being a `px`: a browser drops `font-size:8.6` (#3209).
        let unit = if self.styling() == Styling::PresentationAttributes { "" } else { "px" };
        let len = |v: f64| format!("{}{unit}", fmt_num(v, decimals));
        let face = self.face_names(st);
        let mut p = css::font_props(st, &face, &len);
        if face.recorded {
            let names = [face.first(), &st.font_family, &st.font_style].map(css_string).join(", ");
            let slant = if face.italic { "italic" } else { "normal" };
            p.push((FACE, format!("{names}, {} {slant}", face.weight)));
        }
        // Character paints resolve in the text's space (`to_user` maps it into user space).
        let (bounds, to_user) = space;
        let saved = std::mem::replace(&mut self.xf, to_user);
        if let Paint::Gradient(g) = &st.fill
            && g.gradient.dither
            && g.gradient.kind != GradientKind::Freeform
        {
            self.warn("dithered gradients on characters are written without dither");
        }
        self.fill_props(&st.fill_layer(), FillRule::NonZero, Some(bounds), &mut p);
        // An inside or outside stroke is drawn on the glyph outlines instead
        // ([`Self::aligned_char_strokes`]): SVG strokes text centred only.
        if st.has_stroke() && !aligned(st) {
            if vectorcraft_effects::stroke::trims_inner_lobes() {
                self.warn("Strokes on type kept as text are written without trimming their inner lobes. Outlining the type keeps the trimmed look.");
            }
            // Weight, cap, join, miter limit and dashes as for object strokes; a gradient spans
            // the text grown by half the weight, as on the canvas.
            let layer = st.stroke_layer();
            self.stroke_props(&layer, layer.width, Some(layer.paint_bounds(bounds)), &mut p);
        }
        self.xf = saved;
        p.extend(css::type_props(st, &face, lines, &len, separate));
        p
    }

    /// Type: its characters (live text, or glyph outlines when text is exported as outlines) and,
    /// as the canvas paints them, the object's own fills and strokes on the glyph outlines: those
    /// below the Characters row under the characters, the others over them. The type path paints
    /// behind the characters through the path writer, including its stack filters. The object's own
    /// fill and stroke over characters without paint, and its own stroke under or over filled ones,
    /// are the paint of the live text where that draws the same picture ([`own_paint::own_paint`]).
    /// Characters with a see-through fill are outlines where the fills of one run meet
    /// ([`vectorcraft_effects::run_fills_overlap`]).
    ///
    /// Inline graphics ([`vectorcraft_doc::TextRun::inline`]) are written after the characters as
    /// instances of their symbols (a `<use>` of the symbol's def where it can be shared), all in
    /// one group carrying the object's transparency. The live text skips their characters and
    /// places the text after each one; type on a path with inline graphics is written as outlines
    /// (a `<textPath>` couldn't leave room for the art). A run whose font size measures a height
    /// other than the em box is written at the em size it is drawn at
    /// ([`vectorcraft_text::FontDb::font_heights_resolved`]). Type in a font only the document
    /// carries is live text only with that font embedded ([`Self::carried_font_outlines`]).
    /// `isolated`: the type has nothing below it ([`Writer::wrapped`]).
    pub(super) fn text_node(&mut self, n: &Node, t: &TextObject, isolated: bool) {
        // Only the type path can be the lowest art: the characters and inline graphics can be over other paint.
        let lowest = std::mem::take(&mut self.lowest);
        let doc = self.doc;
        let resolved = doc.inline_resolved(t);
        let heights = vectorcraft_text::FontDb::global().font_heights_resolved(&resolved);
        let t = &*heights;
        let inline = t.runs.iter().any(|r| r.inline.is_some());
        // Ruby is written as outlines with its base text: a reader's <text> can't place it. So is
        // type with warichu, whose stacked lines a reader's <text> can't place either. So are
        // small capitals, superscript and subscript and tab leaders, which SVG text doesn't draw (#3869),
        // and a glyph chosen for a character, which a reader's <text> draws with the default glyph. So
        // is type in one of the document's composite fonts, which a reader can't find by its name,
        // and type with an Adjust Diacritic Position, whose marks a reader's <text> draws where the
        // font puts them.
        let unwritable = t.runs.iter().any(|r| {
            r.style.small_caps.is_some()
                || r.style.position != vectorcraft_doc::CharPosition::Normal
                || r.style.glyph_alternate.is_some()
                || r.style.diacritic_horizontal != 0.0
                || r.style.diacritic_vertical != 0.0
                || vectorcraft_doc::CompositeFont::named(&doc.composite_fonts, &r.style.font_family).is_some()
        }) || std::iter::once(&t.para).chain(&t.paras).any(|p| p.tabs.iter().any(|tab| !tab.leader.is_empty()));
        let contour_text =
            t.runs.iter().any(|r| [&r.style.fill, &r.style.stroke].iter().any(|p| matches!(p, Paint::Gradient(g) if g.contour().is_some())));
        if contour_text && !self.opts.outline_text {
            self.warn("type with contour gradient character paint is exported as outlines and images");
        }
        let db = FontDb::global();
        let lay = vectorcraft_text::laid_out(t);
        let has_overrides = !self.opts.outline_text
            && t.file_fonts.is_some()
            && lay.glyphs.iter().any(|g| {
                db.is_file_font(g.font_id) && t.runs.get(g.run).is_some_and(|r| vectorcraft_text::OtFeatures::has_file_ligature_override(&r.style))
            });
        let retained_boundaries = has_overrides && uses_retained_boundaries(db, t, &lay);
        if retained_boundaries {
            self.warn("type with retained PDF glyph boundaries is exported as outlines");
        }
        let unwritable_hyphen = lay.glyphs.iter().enumerate().any(|(i, g)| lay.marker_text(i).is_none() && lacks_printable_hyphen(g));
        if unwritable_hyphen {
            self.warn("type with a hyphen without a printable character is exported as outlines");
        }
        // A `<tspan>` turns one character about its own pen. A turned letter with marks, a turned
        // ligature and a turned glyph that Glyph Scaling stretches along the line need more.
        let turned_cluster = !t.vertical && t.runs.iter().any(|r| r.style.rotation != 0.0) && {
            let plain = t.plain_text();
            lay.glyphs.iter().enumerate().any(|(i, g)| {
                g.len > 0
                    && t.runs.get(g.run).is_some_and(|r| {
                        r.style.rotation != 0.0
                            && ((g.scale - 1.0).abs() > 1e-9
                                || plain.get(g.byte..g.byte + g.len).is_some_and(|src| shown_text(src, &r.style).chars().count() > 1)
                                || lay.glyphs.get(i + 1).is_some_and(|h| h.len > 0 && h.byte == g.byte))
                    })
            })
        };
        let turned_decoration = !lay.vertical
            && !lay.on_path
            && t.runs.iter().any(|r| !r.text.is_empty() && r.style.rotation != 0.0 && (r.style.underline || r.style.strikethrough));
        if turned_decoration && !self.opts.outline_text {
            self.warn("type with rotated characters and text decorations is exported as outlines to preserve straight bars");
        } else if turned_cluster && !self.opts.outline_text {
            self.warn("type with rotated marks, ligatures or Glyph Scaling is exported as outlines to keep its look");
        }
        // Readers paint glyphs and decoration bars separately, so a see-through fill can show twice.
        let see_through = |opacity: f32| opacity > 0.0 && opacity < 1.0;
        let overlapping = !self.opts.outline_text && {
            use vectorcraft_doc::coverage::{draws_color, paint_shows_below};

            let see_through_fills: Vec<_> = t
                .runs
                .iter()
                .map(|r| {
                    let (fill, opacity) = (&r.style.fill, r.style.fill_opacity);
                    opacity > 0.0 && draws_color(fill) && (see_through(opacity) || paint_shows_below(fill))
                })
                .collect();
            see_through_fills.iter().any(|&f| f)
                && (t.runs.iter().zip(&see_through_fills).any(|(r, &f)| f && (r.style.underline || r.style.strikethrough))
                    || vectorcraft_effects::run_fills_overlap(&lay, |i| see_through_fills.get(i).copied().unwrap_or_default()))
        };
        if overlapping {
            self.warn("type with a see-through fill and overlapping glyphs or text decorations is exported as outlines to keep its look");
        }
        let outlined = self.opts.outline_text
            || overlapping
            || t.vertical
            || !t.ruby.is_empty()
            || t.stacks_warichu()
            || (inline && matches!(t.kind, TextKind::OnPath { .. }))
            || contour_text
            || unwritable
            || retained_boundaries
            || unwritable_hyphen
            || turned_cluster
            || turned_decoration;
        // The strokes of neighboring letters often meet, so type with a see-through one stays text.
        let see_through_stroke = |i: usize| {
            t.runs
                .get(i)
                .filter(|r| r.style.stroke_align == StrokeAlign::Center && see_through(r.style.stroke_opacity) && r.style.has_stroke())
                .map(|r| r.style.stroke_layer())
        };
        if !outlined
            && (0..t.runs.len()).any(|i| see_through_stroke(i).is_some())
            && vectorcraft_effects::run_strokes_overlap(&lay, see_through_stroke)
        {
            self.warn("type with a see-through stroke can look denser where the strokes of its characters meet");
        }
        // Every writer below draws this one layout of the type.
        if lay.ruby_omitted {
            self.warn("Ruby readings were omitted to keep text layout bounded");
        }
        // Fonts the file was to embed that can't be, or that draw the type differently once they are,
        // leave the own paint on the outlines, and so do substitute fonts in a file without embedded fonts.
        let to_user = self.xf * t.xf;
        let own = (!outlined && !self.tiny()).then(|| own_paint::own_paint(n, t, &lay, to_user, self.opts.fewer_tspans)).flatten().filter(|_| {
            if self.opts.embed_fonts {
                self.left_out_font(db, &lay).is_none() && embedded_fonts_draw(t, &lay) && own_paint::settings_suit_other_fonts(t, &lay)
            } else {
                own_paint::named_fonts_draw(t, &lay)
            }
        });
        let t = own.as_ref().map_or(t, |own| &own.text);
        let fade = own.as_ref().map_or(1.0, |own| own.opacity);
        let stroke_first = own.as_ref().is_some_and(|own| own.stroke_first);
        // Text that stands for the outlines is placed as exactly as they are, as type on a path always is.
        let [a, b, c, d, ..] = to_user.as_coeffs();
        let exact = own.is_some() && !matches!(t.kind, TextKind::OnPath { .. }) && [a, b, c, d] != [1.0, 0.0, 0.0, 1.0];
        // A reader adds up the size and the letter spacing over a line, and their rounding with them:
        // two lengths for each glyph.
        let summed = || lay.glyphs.len().saturating_mul(2).saturating_sub(1).checked_ilog10().map_or(0, |d| d as u8 + 1);
        let scaled = stroke_scale(to_user).filter(|_| exact).map_or(0, |s| s.extra_decimals);
        let extra_decimals = if own.is_some() { summed().saturating_add(scaled) } else { 0 };
        let painted = own.is_none() && n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none());
        let chars = |w: &mut Self, n: &Node| {
            let saved = (w.stroke_first, w.exact_type, w.decimals);
            (w.stroke_first, w.exact_type) = (stroke_first, exact);
            w.decimals = w.decimals.saturating_add(extra_decimals);
            let carried = std::mem::replace(&mut w.carried, carried_faces(db, t));
            // The patterns the type paints with can hold type of their own, written meanwhile.
            let outer = std::mem::replace(&mut w.outlined_type, false);
            if outlined {
                w.text_outlines(n, t, &lay);
            } else {
                w.text(n, t, &lay);
            }
            let as_outlines = std::mem::replace(&mut w.outlined_type, outer);
            w.note_type(t, &lay, as_outlines, painted);
            w.carried = carried;
            (w.stroke_first, w.exact_type, w.decimals) = saved;
        };
        // Live type with an inside or outside character stroke writes that stroke apart from the
        // text, in the group.
        let apart = !outlined && t.runs.iter().any(|r| aligned(&r.style));
        // The type path's own fills and strokes paint behind the characters, in the group.
        let framed = n.type_path_shape();
        // SVG Source shows the object's opacity alone on the element that stands for the object, so
        // the opacity of its fill or stroke goes on the text inside a group there.
        let nested = self.opts.editor_markers && fade < 1.0;
        if !painted && !inline && !apart && !nested && framed.is_none() {
            #[cfg(test)]
            DRAW_HANDED.with(|d| d.set(true));
            if fade < 1.0 {
                let mut faded = n.clone();
                faded.opacity *= fade;
                return chars(self, &faded);
            }
            return chars(self, n);
        }
        let id = self.id_attr(n);
        let a = self.attrs(&css::transparency(n));
        let start = self.body.len();
        self.line(&format!("<g{id}{a}>"));
        let art = self.body.len();
        self.depth += 1;
        if let Some(frame) = framed {
            let suppressed = self.suppress_identity;
            self.suppress_identity = true;
            (self.wrapped, self.lowest) = (isolated || n.isolate, lowest);
            self.node_body(&frame);
            self.lowest = false;
            self.suppress_identity = suppressed;
        }
        let bars = vectorcraft_text::decorations(&lay, db, t);
        let all = vectorcraft_effects::whole_type_outline(&lay, &bars, &n.appearance.items);
        let tb = Some(t.xf.transform_rect_bbox(lay.bounds));
        let (below, above) = if own.is_none() { n.appearance.split_contents() } else { (&[][..], &[][..]) };
        let glyphs = |w: &mut Self, items: &[AppearanceItem]| {
            if items.is_empty() || all.is_empty() {
                return;
            }
            for (path, items) in all.rows(items) {
                let pd = PathData::from_bezpath(path).transformed(t.xf);
                let d = w.path_d(&pd, w.xf);
                let ap = vectorcraft_doc::Appearance { items: items.to_vec(), ..Default::default() };
                let suppressed = std::mem::replace(&mut w.suppress_identity, true);
                w.shape(&Node::path(n.id, pd.clone(), ap), &d, None, &[&pd], FillRule::NonZero, tb);
                w.suppress_identity = suppressed;
            }
        };
        glyphs(self, below);
        // The group carries the id and the object's transparency.
        let mut bare = n.clone();
        (bare.opacity, bare.blend, bare.isolate) = (fade, BlendMode::Normal, false);
        let anonymous = std::mem::replace(&mut self.anonymous, true);
        chars(self, &bare);
        for ig in &lay.inlines {
            let Some(art) = t.runs.get(ig.run).and_then(|r| r.inline.as_ref()) else { continue };
            let placement = doc.inline_placement(&art.symbol, t.xf * ig.xf);
            let inst = Node::new(NodeId(u64::MAX), NodeKind::SymbolInstance { symbol: art.symbol.clone(), xf: placement.xf });
            let inline = self.inline_graphic.replace(placement.stroke_scale);
            self.node(&inst);
            self.inline_graphic = inline;
        }
        glyphs(self, above);
        self.anonymous = anonymous;
        self.depth -= 1;
        self.end_type_group(start, art);
    }

    /// Note in [`crate::WrittenType`] how `t`, laid out as `lay`, was written: its characters as
    /// outlines (`outlined`) or as live text, where the outlines of its glyphs can still hold the
    /// fills and strokes of the object (`painted`) and strokes that aren't centered
    /// ([`Self::aligned_char_strokes`]).
    fn note_type(&mut self, t: &TextObject, lay: &vectorcraft_text::TextLayout, outlined: bool, painted: bool) {
        let db = FontDb::global();
        let by_file = &self.carried;
        let carried = |st: &CharStyle| by_file.iter().any(|(family, style, _)| *family == st.font_family && *style == st.font_style);
        if !outlined {
            self.written_type.note_live(db, t, &carried);
        }
        if outlined || painted || t.runs.iter().any(|r| aligned(&r.style)) {
            self.written_type.note_outlined(db, t, lay, &|st| outlined || painted || aligned(st), &carried);
        }
    }

    /// The warning for type `t`, laid out as `lay`, that must be written as outlines because it is
    /// drawn in a font only the document carries ([`vectorcraft_doc::FileFonts`]), which a reader
    /// can't find by its name. `None` when no glyph comes from such a font, or when the file embeds
    /// it with every one of those glyphs: the font's license allows embedding it as a subset (such a
    /// font is one: [`FontFace::embedding`]), no glyph has color art, and none stands for several
    /// characters (subsets hold no ligatures or other layout features). A warning about the license
    /// names the font.
    fn carried_font_outlines(&self, db: &FontDb, t: &TextObject, lay: &vectorcraft_text::TextLayout) -> Option<Cow<'static, str>> {
        use vectorcraft_text::embed::Embedding;
        t.file_fonts.as_ref()?;
        let mut glyphs = lay.glyphs.iter().filter(|g| db.is_file_font(g.font_id)).peekable();
        glyphs.peek()?;
        if !self.opts.embed_fonts {
            return Some("type in a font only the document carries is exported as outlines, which can't be edited as text".into());
        }
        if self.tiny() {
            return Some("type in a font only the document carries is exported as outlines: SVG Tiny 1.2 has no web fonts".into());
        }
        let plain = t.plain_text();
        // The license of each font once: neighboring glyphs mostly share one.
        let mut license: Option<(u32, Embedding)> = None;
        for g in glyphs {
            let embedding = match license {
                Some((id, embedding)) if id == g.font_id => embedding,
                _ => db.face_by_id(g.font_id).map_or(Embedding::Forbidden, |f| f.embedding()),
            };
            license = Some((g.font_id, embedding));
            if embedding == Embedding::Forbidden {
                let font = db.face_by_id(g.font_id).map_or_else(|| "a font".to_string(), |f| format!("the font {} {} that", f.family, f.style));
                return Some(
                    format!("type in {font} only the document carries is exported as outlines: the font's license doesn't allow embedding").into(),
                );
            }
            if g.image.is_some() || g.colour.is_some() {
                return Some("type in a font only the document carries is exported as outlines: color glyphs are not embedded".into());
            }
            if plain.get(g.byte..g.byte + g.len).is_some_and(|s| s.chars().nth(1).is_some()) {
                return Some(
                    "type in a font only the document carries is exported as outlines: its ligatures and combined characters are not embedded".into(),
                );
            }
        }
        None
    }

    /// Whether [`crate::ExportOptions::may_embed_whole`] refuses the whole file of `face`.
    fn whole_font_refused(&self, face: &FontFace) -> bool {
        self.opts.may_embed_whole.is_some_and(|check| !(check.0)(face))
    }

    /// Why [`Self::font_faces`] leaves the font of a glyph of `lay` out of the file, by the font's
    /// license. Color glyphs are never drawn from an embedded font, so theirs don't count.
    fn left_out_font(&self, db: &FontDb, lay: &vectorcraft_text::TextLayout) -> Option<LeftOut> {
        use vectorcraft_text::embed::Embedding;
        let drawn = lay.glyphs.iter().filter(|g| g.image.is_none() && g.colour.is_none());
        let ids: BTreeSet<u32> = drawn.map(|g| g.font_id).collect();
        ids.into_iter().filter_map(|id| db.face_by_id(id)).find_map(|face| match face.embedding() {
            Embedding::Forbidden => Some(LeftOut::License),
            Embedding::Whole if self.whole_font_refused(&face) => Some(LeftOut::Refused),
            Embedding::Whole | Embedding::Subset => None,
        })
    }

    /// Text as glyph outlines: one compound path per run, or one for each of its
    /// [`vectorcraft_effects::TypePaths::rows`], painted like the run (gradients span the whole
    /// text), over its colour glyphs, as on the canvas. `lay` is the layout of `t`.
    fn text_outlines(&mut self, n: &Node, t: &TextObject, lay: &vectorcraft_text::TextLayout) {
        let mut again = None;
        let lay = handed(t, lay, &mut again);
        let db = vectorcraft_text::FontDb::global();
        let mut runs = vec![vectorcraft_effects::TypePaths::default(); t.runs.len()];
        // Each run's glyphs, in layout order.
        let mut run_glyphs = vec![Vec::new(); t.runs.len()];
        for g in &lay.glyphs {
            if let Some(gs) = run_glyphs.get_mut(g.run) {
                gs.push(g);
            }
        }
        // Underline and strikethrough bars join their run's outlines; ruby glyphs are painted
        // with the run of the text they annotate.
        let bars = vectorcraft_text::decorations(lay, db, t);
        for (run, outline) in lay
            .glyphs
            .iter()
            .map(|g| (g.run, &g.outline))
            .chain(lay.ruby.iter().map(|g| (g.run, &g.outline)))
            .chain(bars.iter().map(|(r, b)| (*r, b)))
        {
            if let (Some(bp), Some(run)) = (runs.get_mut(run), t.runs.get(run)) {
                bp.push(outline, run.style.has_stroke());
            }
        }
        let id = self.id_attr(n);
        self.note_outlined(n.id);
        self.outlined_type = true;
        let a = self.attrs(&css::transparency(n));
        // Text outlined because SVG text can't draw it (bent glyphs, vertical type, ruby, effects on
        // a path and the like) names its text for screen readers and search; Convert to Outlines
        // leaves only the paths, except for bent glyphs. Inline graphics are written apart from the
        // glyphs, so their placeholder characters stay out of the name; empty text has none.
        let text: String = t.plain_text().chars().filter(|&c| c != vectorcraft_doc::text::INLINE_CHAR).collect();
        let label = if !text.trim().is_empty() && (!self.opts.outline_text || lay.glyphs.iter().any(|g| g.bend.is_some())) {
            // SVG import names an object by its `aria-label` before its id, so an id that stands for
            // the name is written as `data-name` too, and the object keeps its name.
            let name = match self.names.get(&n.id) {
                Some(named) if !id.is_empty() && !id.contains(" data-name=\"") => format!(" data-name=\"{}\"", xml_attr_escape(named)),
                _ => String::new(),
            };
            format!("{name} role=\"img\" aria-label=\"{}\"", xml_attr_escape(&text))
        } else {
            String::new()
        };
        let saved = (self.xf, self.outer_xf, self.decimals);
        let xf = self.xf * t.xf;
        let scale = stroke_scale(xf).filter(|_| t.runs.iter().any(|r| r.style.has_stroke()));
        let matrix = scale.map(|_| super::paint::exact_matrix(xf));
        let start = self.body.len();
        self.line(&format!("<g{id}{a}{label}>"));
        let art = self.body.len();
        self.depth += 1;
        self.xf = xf;
        for ((bp, run), glyphs) in runs.iter().zip(&t.runs).zip(&run_glyphs) {
            // Colour glyphs paint themselves, under their run's paint: bitmap glyphs (emoji) as
            // their images, COLR and SVG glyphs as their art.
            for g in glyphs {
                if let Some((image, to_text)) = g.placed_image() {
                    let image_xf = xf * to_text;
                    let m = if scale.is_some() { super::paint::exact_matrix(image_xf) } else { self.matrix(image_xf) };
                    let href = self.made_href(&image.blob);
                    let ImageTag { name, size, aspect, href } = self.image_tag(href, &image.width.to_string(), &image.height.to_string());
                    self.line(&format!("<{name}{size} transform=\"{m}\"{aspect} xlink:href=\"{href}\"/>"));
                }
                if let Some(art) = g.placed_colour(Affine::IDENTITY) {
                    self.node(&art);
                }
            }
            if bp.is_empty() {
                continue;
            }
            if let Some(matrix) = &matrix {
                self.line(&format!("<g transform=\"{matrix}\">"));
                self.depth += 1;
                self.glyph_space(xf, scale);
            }
            let mut appearance = run.style.appearance();
            if self.stroke_first {
                appearance.items.reverse();
            }
            for (path, items) in bp.rows(&appearance.items) {
                let appearance = vectorcraft_doc::Appearance { items: items.to_vec(), ..Default::default() };
                self.glyphs_path(path, appearance, lay.bounds, scale);
            }
            if matrix.is_some() {
                (self.xf, self.outer_xf, self.decimals) = (xf, saved.1, saved.2);
                self.depth -= 1;
                self.line("</g>");
            }
        }
        (self.xf, self.outer_xf, self.decimals) = saved;
        self.depth -= 1;
        self.end_type_group(start, art);
    }

    /// Ends the group of a type object that starts at `start`, with its content from `art` on. One without
    /// content, as for spaces written as outlines, is taken out again, except where SVG Source shows each
    /// object as its own element.
    fn end_type_group(&mut self, start: usize, art: usize) {
        if self.body.len() == art && !self.opts.editor_markers {
            self.body.truncate(start);
        } else {
            self.line("</g>");
        }
    }

    /// Point and area type, every laid-out line at its own position: wraps, indents, tabs and
    /// spacing come out as on the canvas. Centred and right-aligned lines are anchored
    /// (`text-anchor`) at their centre or right end, so they stay aligned in a viewer whose font
    /// differs; other lines are placed where each style run (and, justified, each word) starts.
    /// `lay` is the layout of `t`.
    fn text(&mut self, n: &Node, t: &TextObject, lay: &vectorcraft_text::TextLayout) {
        let mut again = None;
        let lay = handed(t, lay, &mut again);
        let undirected = without_unused_directions(t);
        let t = undirected.as_ref().unwrap_or(t);
        // Bidirectional text has a character drawn right to left, a right-to-left line, or a run set
        // Right to Left. It stays live when a reader draws each line as the layout does
        // ([`bidi_lines`]). Otherwise it keeps its look as outlines, including on a path.
        let rtl_runs = t.runs.iter().any(|r| !r.text.is_empty() && r.style.char_direction == Some(vectorcraft_doc::ParaDirection::RightToLeft));
        // A line without glyphs has no look to keep, unless it is on a path with no room for its
        // text, which live type would write.
        let unfit = matches!(t.kind, TextKind::OnPath { .. }) && t.runs.iter().any(|r| !r.text.is_empty());
        let rtl_lines = lay.lines.iter().any(|l| l.rtl && (unfit || l.glyph_start < l.glyph_end));
        if lay.glyphs.iter().any(|g| g.rtl) || rtl_lines || rtl_runs {
            let embedded = self.opts.embed_fonts && !self.tiny();
            let Some((rtl, lines)) = bidi_lines(t, lay).filter(|_| !embedded || embedded_fonts_draw_bidi(t, lay)) else {
                self.warn(BIDI_OUTLINE_WARNING);
                return self.text_outlines(n, t, lay);
            };
            if let Some(why) = self.carried_font_outlines(FontDb::global(), t, lay) {
                self.warn(&why);
                return self.text_outlines(n, t, lay);
            }
            if let Some(why) = embedded.then(|| self.left_out_font(FontDb::global(), lay)).flatten() {
                self.warn(match why {
                    LeftOut::License => "bidirectional text is exported as outlines: its font's license doesn't allow embedding",
                    LeftOut::Refused => {
                        "bidirectional text is exported as outlines: its font can only be embedded whole, and its file is outside the allowed read scope"
                    }
                });
                return self.text_outlines(n, t, lay);
            }
            return self.bidi_text(n, t, lay, rtl, &lines);
        }
        let on_path = if let TextKind::OnPath { path, start, end } = &t.kind {
            // A reader lays a `<textPath>`'s glyphs straight: joined glyphs bent along the path
            // keep their look as outlines.
            if lay.glyphs.iter().any(|g| g.bend.is_some()) {
                self.warn("joined type bent along a path is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // `<textPath>` has a start offset only: an end bracket, Align to Path and Spacing
            // keep their look as outlines. An end bracket that takes the type once round a closed
            // path draws type that fits as type with no end bracket. Type that overflows it is cut
            // before the first glyph that ends past the bracket, and starts at the start bracket
            // also when centered or right-aligned; a reader cuts a `<textPath>` by the glyphs'
            // middles and aligns the whole text.
            let once_round = path.is_closed() && t.kind.path_span().is_some_and(|(from, to)| to - from >= 1.0 - 1e-9);
            if (end.is_some() && (!once_round || lay.overflow)) || t.path_align != vectorcraft_doc::PathAlign::Baseline || t.path_spacing != 0.0 {
                self.warn("type on a path with an end bracket, Align to Path or Spacing is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // A line that runs on past a closed path's start is outlined, with an end bracket or
            // without one: an SVG 1.1 reader draws no glyph past the path's end.
            if once_round && !stays_on_closed_path(path, lay) {
                self.warn("type on a closed path that runs on past the path's start is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // So is type of a right-to-left paragraph that overflows its path, with an end bracket or
            // without one.
            if lay.overflow && lay.lines.first().is_some_and(|line| line.para_rtl) {
                self.warn("right-to-left type that overflows its path is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // The `<textPath>` writes a paragraph break as a space, for which the layout leaves no
            // room: the space moves the type after it and can take it past the path's end. A break
            // that ends the text moves only a line that is centered or right-aligned.
            let plain = t.plain_text();
            let from_end = matches!(path_justify(t, lay), Justify::Center | Justify::JustifyCenter | Justify::Right | Justify::JustifyRight);
            let broken = if from_end { plain.as_str() } else { plain.trim_end_matches('\n') };
            if once_round && broken.contains('\n') {
                self.warn("type on a closed path with a paragraph break is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // A break between the characters of a right-to-left paragraph's line does that on an open path
            // too.
            if lay.lines.first().is_some_and(|line| line.para_rtl) && plain.trim_end_matches('\n').contains('\n') {
                self.warn("right-to-left type on a path with a paragraph break is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // A reader turns each `<textPath>` glyph with the path, as Rainbow does: Skew, 3D
            // Ribbon, Stair Step and Gravity keep their look as outlines.
            if t.path_effect != vectorcraft_doc::PathEffect::Rainbow {
                self.warn("type on a path with an effect other than Rainbow is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // It cannot hang glyphs outside the start bracket either.
            if hangs_on_path(t, lay) {
                self.warn("type on a path with glyphs hanging outside its brackets is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // The space before the first character is written as its `dx`; one before a character
            // after a line break, which the `<textPath>` writes as a space, keeps its look as outlines.
            let plain = t.plain_text();
            let mut at = 0;
            let spaced_break = t.runs.iter().any(|r| {
                let start = at;
                at += r.text.len();
                r.style.kerning_before != 0.0 && (start..at).any(|b| b > 0 && vectorcraft_text::line_start_space(&plain, b, &r.style, false) != 0.0)
            });
            if spaced_break {
                self.warn("type on a path with space before a character after a line break is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // A `<textPath>` places its characters one after the other: Insert Aki keeps its look as
            // outlines.
            if t.runs.iter().any(|r| r.style.aki_left != 0.0 || r.style.aki_right != 0.0) {
                self.warn("type on a path with Insert Aki is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // Tsume does as well.
            if t.runs.iter().any(|r| r.style.tsume != 0.0) {
                self.warn("type on a path with Tsume is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // Optical kerning is the layout's own: a reader sets the font's. A kerning value replaces it.
            if t.runs.iter().any(|r| !r.text.is_empty() && r.style.optical_kerning && r.style.kerning.is_none()) {
                self.warn("type on a path with Optical kerning is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // Whole-point advances are the layout's: a reader sets the font's own widths.
            if t.system_layout || !t.fractional_widths {
                self.warn("type on a path with System Layout on or Fractional Widths off is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // The font size, which carries the Vertical Scale, widens the characters as well: type
            // whose Horizontal Scale differs keeps its look as outlines.
            if t.runs.iter().any(|r| !r.text.is_empty() && uneven_scale(&r.style)) {
                self.warn("type on a path with different Horizontal and Vertical Scale is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // So does type whose characters are turned on their own.
            if t.runs.iter().any(|r| !r.text.is_empty() && r.style.rotation != 0.0) {
                self.warn("type on a path with Character Rotation is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // Justification…'s Desired word and letter spacing and glyph scaling do too.
            if (0..t.paragraph_count()).any(|i| !t.layout_justification(t.para_at(i)).desired_is_default()) {
                self.warn("type on a path with Justification spacing or glyph scaling is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // A `<textPath>` holds the characters of the text, not the bullets or numbers drawn
            // before them.
            if !lay.markers.is_empty() {
                self.warn("type on a path with bullets or numbers is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            // Nor the character a repeat mark is drawn as in the mark's width (Kurikaeshi Moji Shori).
            if !lay.repeat_marks.is_empty() {
                self.warn("type on a path that starts with a repeat mark drawn as the character it repeats is outlined to keep its look");
                return self.text_outlines(n, t, lay);
            }
            Some((path, *start))
        } else {
            None
        };
        if standard_rtl_letter(t) {
            self.warn(BIDI_OUTLINE_WARNING);
            return self.text_outlines(n, t, lay);
        }
        // Last, so type outlined for a reason above names that reason alone.
        if let Some(why) = self.carried_font_outlines(FontDb::global(), t, lay) {
            self.warn(&why);
            return self.text_outlines(n, t, lay);
        }
        if let Some((path, start)) = on_path {
            let line = t.runs.iter().map(|run| shown_text(&run.text, &run.style)).collect::<String>();
            if reader_reorders(&[line]) {
                self.warn(BIDI_OUTLINE_WARNING);
                return self.text_outlines(n, t, lay);
            }
            return self.text_on_path(n, t, lay, path, start);
        }
        let lines = text_lines(t, lay, self.opts.fewer_tspans);
        if !self.opts.fewer_tspans
            && let Some(why) = layout_spacing_outlines(t, lay, &lines)
        {
            self.warn(why);
            return self.text_outlines(n, t, lay);
        }
        let written = || lines.iter().map(|line| line.segs.iter().map(|seg| seg.text.as_str()).collect()).collect::<Vec<String>>();
        if lines.iter().flat_map(|line| &line.segs).any(|seg| vectorcraft_text::can_set_rtl(&seg.text)) && reader_reorders(&written()) {
            self.warn(BIDI_OUTLINE_WARNING);
            return self.text_outlines(n, t, lay);
        }
        self.note_fonts(t, lay);
        // `drawn` holds the styles the layout draws the text in: Shrink Text to Fit scales its sizes, explicit leading and baseline shifts.
        let fitted = (lay.fit_scale != 1.0).then(|| vectorcraft_text::scaled(t, lay.fit_scale));
        let drawn = fitted.as_ref().unwrap_or(t);
        // Each line is anchored as its paragraph is aligned. A tab starts a new chunk at its
        // stop, and so does the text after an inline graphic: lines with tabs, and text with
        // inline graphics, are never anchored.
        let has_inline = t.runs.iter().any(|r| r.inline.is_some());
        let anchors: Vec<Option<(&str, f64)>> = lines
            .iter()
            .map(|l| {
                match l.justify {
                    Justify::Center => Some(("middle", 0.5)),
                    Justify::Right => Some(("end", 1.0)),
                    _ => None,
                }
                .filter(|_| !has_inline && !l.segs.iter().any(|s| s.brk))
            })
            .collect();
        // Every line anchored alike (the text's only paragraph style, typically): the <text>
        // carries the anchor. Otherwise each anchored line is a <tspan> carrying its own.
        let uniform = anchors.first().copied().filter(|a| a.is_some() && anchors.iter().all(|b| b == a)).flatten();
        // The <text> element's user space is text space.
        let space = (lay.bounds, Affine::IDENTITY);
        // The base paint belongs to a written segment, not an inline placeholder or empty run.
        let Some(first) = lines.first().and_then(|line| line.segs.first()).and_then(|seg| drawn.runs.get(seg.run)) else { return };
        let outer_xf = self.outer_xf;
        self.outer_xf = outer_xf * self.xf * t.xf;
        let separate = t.source_spacing_in_use().is_some_and(|spacing| spacing.separate);
        let mut base_props = self.char_props(&first.style, space, None, separate);
        // A `<tspan>` cannot undo an ancestor's decoration. Keep it on each run, including
        // when the base style comes from a decorated run after an empty run or inline graphic.
        base_props.retain(|(k, _)| !k.starts_with("text-decoration"));
        let base = TextBase { props: base_props, space, separate, anchored: uniform.is_some() };
        let mut props = base.props.clone();
        if let Some((a, _)) = uniform {
            props.push(("text-anchor", a.into()));
        }
        let starts: Vec<Option<(f64, f64)>> = lines.iter().zip(&anchors).map(|(l, a)| line_start(&l.segs, a.map(|a| a.1))).collect();
        let mut s = self.text_tag(n, t, props, starts.iter().flatten().next().copied());
        for ((line, start), anchor) in lines.iter().zip(starts).zip(&anchors) {
            let Some(start) = start else { continue };
            match anchor.filter(|_| uniform.is_none()) {
                // A line anchored on its own: one positioned <tspan> with the anchor around it.
                Some((a, _)) => {
                    s.push_str(&format!("<tspan x=\"{}\" y=\"{}\" text-anchor=\"{a}\">", self.num(start.0), self.num(start.1)));
                    let inner = TextBase { anchored: true, ..base.clone() };
                    self.text_line(&mut s, drawn, &line.segs, start, &inner, false);
                    s.push_str("</tspan>");
                }
                None => self.text_line(&mut s, drawn, &line.segs, start, &base, true),
            }
        }
        self.outer_xf = outer_xf;
        s.push_str("</text>");
        self.line(&s);
        self.aligned_char_strokes(t, lay);
    }

    /// The start tag of the `<text>` of type `t` with the properties `props` and the object's
    /// transparency. It carries the first line's position `at` too, so readers that place text by
    /// its own x/y start where the first line does.
    fn text_tag(&mut self, n: &Node, t: &TextObject, mut props: Props, at: Option<(f64, f64)>) -> String {
        self.paint_order(&mut props);
        props.extend(css::transparency(n));
        let id = self.id_attr(n);
        let a = self.attrs(&props);
        let m = self.xf * t.xf;
        let matrix = if self.exact_type { super::paint::exact_matrix(m) } else { self.matrix(m) };
        let tr = if m == Affine::IDENTITY { String::new() } else { format!(" transform=\"{matrix}\"") };
        let at = match at {
            Some((x, y)) => format!(" x=\"{}\" y=\"{}\"", self.num(x), self.num(y)),
            None => String::new(),
        };
        format!("<text{id}{tr}{at} xml:space=\"preserve\"{a}>")
    }

    /// Paint the stroke of a `<text>` under its fill, when the type being written has it there
    /// (<https://www.w3.org/TR/SVG2/painting.html#PaintOrder>).
    fn paint_order(&self, props: &mut Props) {
        if self.stroke_first {
            props.push(("paint-order", "stroke".into()));
        }
    }

    /// Bidirectional point and area type `t`, laid out as `lay`: its `lines` ([`bidi_lines`]) in
    /// logical order, each a `<tspan>` placed once, with its runs nested in it. The `<text>` has
    /// the base direction (`rtl`) and each run its Character Direction ([`direction_props`]), from
    /// which a reader puts the characters in visual order
    /// (https://www.w3.org/TR/SVG11/text.html#RelationshipWithBi-directionality).
    fn bidi_text(&mut self, n: &Node, t: &TextObject, lay: &vectorcraft_text::TextLayout, rtl: bool, lines: &[BidiLine]) {
        self.note_fonts(t, lay);
        // As for left-to-right text: the styles the layout draws, in text space, without decorations
        // on the `<text>`.
        let fitted = (lay.fit_scale != 1.0).then(|| vectorcraft_text::scaled(t, lay.fit_scale));
        let drawn = fitted.as_ref().unwrap_or(t);
        let space = (lay.bounds, Affine::IDENTITY);
        let Some(first_line) = lines.first() else { return };
        let Some(first) = first_line.segs.first().and_then(|seg| drawn.runs.get(seg.run)) else { return };
        let separate = t.source_spacing_in_use().is_some_and(|spacing| spacing.separate);
        let mut base_props = self.char_props(&first.style, space, None, separate);
        base_props.retain(|(k, _)| !k.starts_with("text-decoration"));
        let mut props = base_props.clone();
        if rtl {
            props.push(("direction", "rtl".into()));
        }
        // Lines anchored alike: the <text> carries the anchor.
        let uniform = lines.iter().all(|l| l.anchor == first_line.anchor);
        if uniform && first_line.anchor != "start" {
            props.push(("text-anchor", first_line.anchor.into()));
        }
        let base = TextBase { props: base_props, space, separate, anchored: true };
        let mut s = self.text_tag(n, t, props, Some(first_line.at));
        for line in lines {
            let (x, y) = line.at;
            let anchor = if uniform { String::new() } else { format!(" text-anchor=\"{}\"", line.anchor) };
            s.push_str(&format!("<tspan x=\"{}\" y=\"{}\"{anchor}>", self.num(x), self.num(y)));
            self.text_line(&mut s, drawn, &line.segs, line.at, &base, false);
            s.push_str("</tspan>");
        }
        s.push_str("</text>");
        self.line(&s);
        self.aligned_char_strokes(t, lay);
    }

    /// The inside and outside character strokes of live type `t`, laid out as `lay`, over its text
    /// (which goes without them, see [`Self::char_props`]): each such run's stroke on its glyph
    /// outlines. The text stays live; only the stroke follows the outlines.
    fn aligned_char_strokes(&mut self, t: &TextObject, lay: &vectorcraft_text::TextLayout) {
        if !t.runs.iter().any(|r| aligned(&r.style)) {
            return;
        }
        let mut again = None;
        let lay = handed(t, lay, &mut again);
        let db = vectorcraft_text::FontDb::global();
        let bars = vectorcraft_text::decorations(lay, db, t);
        // Each such run's glyph outlines and then its bars, in layout order.
        let mut outlines = vec![BezPath::new(); t.runs.len()];
        for (run, outline) in lay.glyphs.iter().map(|g| (g.run, &g.outline)).chain(bars.iter().map(|(r, b)| (*r, b))) {
            if let Some(bp) = outlines.get_mut(run).filter(|_| t.runs.get(run).is_some_and(|r| aligned(&r.style))) {
                bp.extend(vectorcraft_effects::type_outline(outline, true).iter());
            }
        }
        // The glyphs stay in text space; the text's transform joins the document's meanwhile.
        let saved = (self.xf, self.outer_xf, self.decimals);
        let xf = self.xf * t.xf;
        let scale = stroke_scale(xf);
        if scale.is_some() {
            self.line(&format!("<g transform=\"{}\">", super::paint::exact_matrix(xf)));
            self.depth += 1;
        }
        self.glyph_space(xf, scale);
        for (run, bp) in t.runs.iter().zip(&outlines).filter(|(r, _)| aligned(&r.style)) {
            if bp.elements().is_empty() {
                continue;
            }
            let ap = vectorcraft_doc::Appearance { items: vec![AppearanceItem::Stroke(run.style.stroke_layer())], ..Default::default() };
            self.glyphs_path(bp, ap, lay.bounds, scale);
        }
        if scale.is_some() {
            self.depth -= 1;
            self.line("</g>");
        }
        (self.xf, self.outer_xf, self.decimals) = saved;
    }

    /// Length-changing transforms go on the group so all paints are defined in text space.
    fn glyph_space(&mut self, xf: Affine, scale: Option<StrokeScale>) {
        self.xf = if scale.is_some() { Affine::IDENTITY } else { xf };
        if let Some(scale) = scale {
            self.outer_xf *= xf;
            self.decimals = self.decimals.saturating_add(scale.extra_decimals);
        }
    }

    /// Paint the glyphs using the whole layout as the paint box.
    fn glyphs_path(&mut self, path: &BezPath, appearance: vectorcraft_doc::Appearance, bounds: Rect, scale: Option<StrokeScale>) {
        // The text group, rather than any individual piece, owns the object identity.
        let suppressed = std::mem::replace(&mut self.suppress_identity, true);
        // Character strokes are outlined in text space before the instance transforms them.
        let saved_stroke_space = std::mem::replace(&mut self.stroke_space, StrokeSpace::Text);
        let saved_group_xf = std::mem::replace(&mut self.group_xf, scale.map_or(Affine::IDENTITY, |s| s.group_xf));
        let path = PathData::from_bezpath(path);
        let glyphs = Node::path(NodeId(u64::MAX), path.clone(), appearance);
        let around = self.around_stretch;
        self.around_stretch *= scale.map_or(1.0, |s| s.stretch);
        self.glyph_shape(&glyphs, &path, bounds, scale.and_then(|s| s.outline_scale));
        self.around_stretch = around;
        self.group_xf = saved_group_xf;
        self.stroke_space = saved_stroke_space;
        self.suppress_identity = suppressed;
    }

    /// One line of laid-out text starting at `start`. Default: a positioned `<tspan>` per segment with
    /// characters in the file (only the first such segment of an anchored line). Fewer tspans: one positioned `<tspan>` per line with
    /// the style changes nested in it, positioned again only after tabs and inline graphics.
    /// Baseline shifts are relative (`dy`), undone by the next segment that isn't shifted. So is how
    /// far Character Alignment moves characters from the baseline of the last position given.
    /// `positioned`: false when the caller already positioned the line (an outer `<tspan>`).
    fn text_line(&mut self, s: &mut String, t: &TextObject, line: &[Segment], start: (f64, f64), base: &TextBase, positioned: bool) {
        let fewer = self.opts.fewer_tspans && positioned;
        if fewer {
            s.push_str(&format!("<tspan x=\"{}\" y=\"{}\">", self.num(start.0), self.num(start.1)));
        }
        let mut place = !fewer && positioned;
        // The last position's `y`, and how far above it the current text position is.
        let (mut placed_y, mut shift) = (start.1, 0.0);
        for seg in line {
            let Some(run_style) = t.runs.get(seg.run).map(|r| &r.style) else { continue };
            let marker_style;
            let st = if seg.marker {
                marker_style = vectorcraft_doc::text::ParaList::marker_style(run_style);
                &marker_style
            } else {
                run_style
            };
            let mut attrs = String::new();
            let text = xml_text(&seg.text);
            // A reader takes a position or a `dy` with a character: a segment without one can't carry
            // them, and the next segment with one takes the position.
            if !text.is_empty() {
                if place || seg.turn_dy.is_some() {
                    let (x, y) = if base.anchored { start } else { (seg.x, seg.y) };
                    attrs.push_str(&format!(" x=\"{}\" y=\"{}\"", self.num(x), self.num(y)));
                    (placed_y, shift) = (y, 0.0);
                    place = false;
                }
                let rise = seg.turn_dy.map_or(st.baseline_shift, |dy| -dy);
                attrs.push_str(&self.shift_dy(&mut shift, rise + (placed_y - seg.y)));
            }
            // After a tab, an inline graphic or a justified word space, and before a character that a
            // reader would draw elsewhere, the next segment is placed.
            place |= seg.brk || (!fewer && !base.anchored && positioned);
            if uneven_scale(st) || seg.scale != 1.0 {
                let length = seg.advance * seg.scale + seg.repeat_widen;
                attrs.push_str(&format!(" textLength=\"{}\" lengthAdjust=\"spacingAndGlyphs\"", self.num(length)));
            }
            if st.rotation != 0.0 {
                attrs.push_str(&format!(" rotate=\"{}\"", self.num(-st.rotation)));
            }
            self.note_sources(&st.fill, &st.fill_source_inks);
            let props = self.char_props(st, base.space, seg.decoration_metrics(st), base.separate);
            let mut diff = run_diff(&base.props, spaced_props(props, seg.unspaced));
            diff.extend(direction_props(st));
            attrs.push_str(&self.attrs(&diff));
            write_run_language(&mut attrs, st);
            if attrs.is_empty() && fewer {
                s.push_str(&text);
            } else {
                s.push_str(&format!("<tspan{attrs}>{text}</tspan>"));
            }
        }
        if fewer {
            s.push_str("</tspan>");
        }
    }

    /// The `dy` that takes text from `shift` above its baseline to `to` above it; empty where they are
    /// the same at the file's precision. On a path, `dy` moves the text off the path. `shift` becomes
    /// what the file has written, so rounding doesn't add up over many changes.
    fn shift_dy(&self, shift: &mut f64, to: f64) -> String {
        let dy = self.num(*shift - to);
        if dy == "0" {
            return String::new();
        }
        *shift -= dy.parse::<f64>().unwrap_or(0.0);
        format!(" dy=\"{dy}\"")
    }

    /// The place in [`Self::fonts`] of `face` as `names` describes it, added when it isn't there yet.
    fn font_place(&mut self, face: &Arc<FontFace>, names: &css::FaceNames) -> usize {
        let (family, weight, italic, stretch) = names.description();
        let place: FontPlace = (face.id(), weight, italic, stretch, css::folded_family(family).collect());
        *self.font_places.entry(place).or_insert_with(|| {
            self.fonts.push(FontUse {
                family: family.to_string(),
                weight,
                italic,
                stretch,
                face: face.clone(),
                chars: BTreeSet::new(),
                composed: BTreeSet::new(),
                shaped: BTreeSet::new(),
                unshaped: BTreeSet::new(),
            });
            self.fonts.len() - 1
        })
    }

    /// Record the characters of laid-out type `t` under the faces that supply them, for
    /// [`Self::font_faces`] (when fonts are embedded).
    fn note_fonts(&mut self, t: &TextObject, lay: &vectorcraft_text::TextLayout) {
        if !self.opts.embed_fonts || self.opts.outline_text {
            return;
        }
        if self.tiny() {
            return self.warn("SVG Tiny 1.2 has no web fonts: fonts are not embedded");
        }
        let db = FontDb::global();
        let plain = t.plain_text();
        let standard_paragraphs = standard_paragraphs(t, &plain);
        let mut face: Option<Arc<FontFace>> = None;
        // The names of the run the glyphs are in: a run's glyphs mostly follow each other.
        let mut run_names: Option<(usize, Arc<css::FaceNames>)> = None;
        // The run and font of the last glyph, and their place in `self.fonts`.
        let mut last: Option<(usize, u32, usize)> = None;
        for (i, g) in lay.glyphs.iter().enumerate() {
            let Some(st) = t.runs.get(g.run).map(|r| &r.style) else { continue };
            // A colour font's subset would hold no bitmaps or COLR layers: its emoji are left to the
            // viewer.
            if g.image.is_some() || g.colour.is_some() {
                self.warn("colour emoji fonts are not embedded: viewers show emoji in their own fonts");
                continue;
            }
            if face.as_ref().is_none_or(|f| f.id() != g.font_id) {
                face = db.face_by_id(g.font_id);
            }
            let Some(f) = &face else { continue };
            let names = match &run_names {
                Some((run, names)) if *run == g.run => names.clone(),
                _ => {
                    let names = self.face_names(st);
                    run_names = Some((g.run, names.clone()));
                    names
                }
            };
            let at = match last {
                Some((run, id, at)) if (run, id) == (g.run, f.id()) => at,
                _ => {
                    let at = self.font_place(f, &names);
                    last = Some((g.run, f.id(), at));
                    at
                }
            };
            let Some(FontUse { chars, composed, shaped, unshaped, .. }) = self.fonts.get_mut(at) else { continue };
            // As written: a list marker's characters, a hyphen where a line breaks, capitals for All
            // Caps, the style's Digits, the character a repeat mark is drawn as.
            if let Some(c) = shown_repeat(lay, i, g) {
                chars.insert(c);
                continue;
            }
            let src = lay
                .marker_text(i)
                .unwrap_or_else(|| if g.len == 0 { drawn_hyphen(g).unwrap_or("-") } else { plain.get(g.byte..g.byte + g.len).unwrap_or("") });
            let src: String = src.chars().filter(|c| !c.is_control() && *c != '\u{ad}').collect();
            let shown = vectorcraft_text::cased_text(&src, st.digits, st.all_caps);
            chars.extend(shown.chars());
            let paragraph = standard_paragraphs.get(standard_paragraphs.partition_point(|p| p.end <= g.byte));
            let standard = paragraph.is_some_and(|p| p.contains(&g.byte));
            // Keep the parts of decomposed characters and each letter formed during composition.
            let parts = f.composed_in_cluster(&shown);
            for c in shown.chars().chain(parts.iter().copied()) {
                let set = if standard && own_paint::is_complex(c) { &mut *unshaped } else { &mut *shaped };
                set.insert(c);
            }
            composed.extend(parts);
        }
    }

    /// The font file to embed for the characters `chars` that `used` takes from its face: a subset, or
    /// the whole face with a note that says why. One that [`crate::ExportOptions::may_embed_whole`]
    /// refuses to embed whole is subset where it can be. A warning says when a subset takes away what
    /// places the marks and joins the letters of a script that needs it, and when a style of a variable
    /// font can't place the marks exactly. `None`, with a warning, when the font is left out of the file.
    fn embedded_font(&mut self, used: &FontUse, chars: &[char]) -> Option<vectorcraft_text::embed::EmbeddedFont> {
        let face = &used.face;
        let name = format!("{} {}", face.family, face.style);
        let refused = self.whole_font_refused(face);
        let by_layout = face.needs_layout_for(&used.shaped.iter().copied().collect::<Vec<_>>());
        let embedded = if refused || !by_layout { face.embed_subset(chars) } else { face.embed(chars) };
        let Some(font) = embedded else {
            let why = if face.embedding() == vectorcraft_text::embed::Embedding::Forbidden {
                format!("the license of the font {name} doesn't allow embedding")
            } else {
                format!("the font {name} can't be written into the file")
            };
            self.warn(&format!("{why}: viewers show its type in their own fonts"));
            return None;
        };
        match (font.subset, refused) {
            (true, _) if by_layout => {
                let why = if refused { "its file is outside the allowed read scope" } else { "it can't be written whole" };
                self.warn(&format!(
                    "the font {name} is embedded without the layout features that place its marks and join its letters: they need the whole font, and {why}"
                ));
            }
            (true, _) => {}
            (false, true) => {
                self.warn(&format!(
                    "the font {name} can only be embedded whole, and its file is outside the allowed read scope: viewers show its type in their own fonts"
                ));
                return None;
            }
            (false, false) => {
                let why = if face.embedding() == vectorcraft_text::embed::Embedding::Whole {
                    "its license doesn't allow subsetting"
                } else if by_layout {
                    "a subset would lose the layout features that place its marks and join its letters"
                } else {
                    "its outlines can't be subset"
                };
                self.note_setting(&format!("the font {name} is embedded whole: {why}"));
                self.warn_of_layout(used, &name, by_layout);
            }
        }
        Some(font)
    }

    /// The warnings about type that the face of `used`, named `name` and embedded whole, sets by its
    /// layout features otherwise than the layout does: marks of a style of a variable font, when type
    /// needs those features (`by_layout`), and complex scripts that a Standard composer leaves unshaped.
    fn warn_of_layout(&mut self, used: &FontUse, name: &str, by_layout: bool) {
        let face = &used.face;
        if by_layout && face.marks_vary() {
            self.warn(&format!(
                "the font {name} is embedded with the positions its marks have in the font's default style: they may be slightly off in this one"
            ));
        }
        // The static font of a variable font's style has layout features only where type needs them.
        let has_features = by_layout || face.variations().is_empty();
        if has_features && face.needs_layout_for(&used.unshaped.iter().copied().collect::<Vec<_>>()) {
            self.warn(&format!(
                "type in {name} is set by a Standard composer, which doesn't join letters or place marks: the font is embedded whole, so viewers may do so"
            ));
        }
    }

    /// The `@font-face` rules of the faces type uses ([`ExportOptions::embed_fonts`]): each face
    /// subset to its characters, whole or left out ([`Self::embedded_font`]). Faces
    /// sharing a description, as a face and those drawn for the characters it lacks do, cover their
    /// own characters (`unicode-range`); where two of them share characters as well, a warning says
    /// that browsers draw those in one of the faces.
    pub(super) fn font_faces(&mut self) -> Vec<String> {
        let uses = std::mem::take(&mut self.fonts);
        self.font_places.clear();
        let mut rules = Vec::new();
        fn described_alike(a: &FontUse, b: &FontUse) -> bool {
            (a.weight, a.italic, a.stretch) == (b.weight, b.italic, b.stretch) && css::same_family(&a.family, &b.family)
        }
        let mut clashing: Vec<&String> = vec![];
        for (i, u) in uses.iter().enumerate() {
            let clash = uses
                .get(..i)
                .unwrap_or_default()
                .iter()
                .any(|o| described_alike(o, u) && o.face.id() != u.face.id() && !o.chars.is_disjoint(&u.chars));
            if clash && !clashing.iter().any(|f| css::same_family(f, &u.family)) {
                clashing.push(&u.family);
            }
        }
        for family in clashing {
            self.warn(&format!(
                "type in {family} uses faces of one weight, style and width that share characters: browsers draw those characters in one of the embedded faces"
            ));
        }
        for u in &uses {
            let chars: Vec<char> = u.chars.union(&u.composed).copied().collect();
            let Some(font) = self.embedded_font(u, &chars) else { continue };
            let alike: Vec<&FontUse> = uses.iter().filter(|o| described_alike(o, u)).collect();
            let range = if alike.len() > 1 {
                // A character written in another of the faces stays with that face.
                let own = |c: &char| u.chars.contains(c) || !alike.iter().any(|o| o.chars.contains(c));
                format!(";unicode-range:{}", unicode_range(&chars.iter().copied().filter(own).collect()))
            } else {
                String::new()
            };
            let stretch = u.stretch.map(|w| format!(";font-stretch:{}%", fmt_num(f64::from_bits(w), 3))).unwrap_or_default();
            let (mime, format) = if font.cff { ("font/otf", "opentype") } else { ("font/ttf", "truetype") };
            rules.push(format!(
                "@font-face{{font-family:{};font-weight:{};font-style:{}{stretch};src:url(data:{mime};base64,{}) format(\"{format}\"){range}}}",
                css_string(&u.family),
                u.weight,
                if u.italic { "italic" } else { "normal" },
                base64_encode(&font.data)
            ));
        }
        rules
    }

    /// Type on a path, laid out as `lay`: a `<textPath>` along the path (a def).
    fn text_on_path(&mut self, n: &Node, t: &TextObject, lay: &vectorcraft_text::TextLayout, path: &PathData, start: f64) {
        let id = self.id_attr(n);
        let pid = self.fresh_id("text-path");
        // The path is written in the <text> element's user space: the document's when the type is only
        // moved or turned. Otherwise it is text space, and the <text> carries the transform, which
        // scales the type as well as the path and keeps reflected type on its side of the path.
        let m = self.xf * t.xf;
        let scale = stroke_scale(m);
        let moved = scale.is_none() && m.determinant() > 0.0;
        let to_user = if moved { m } else { Affine::IDENTITY };
        let tr = if moved { String::new() } else { format!(" transform=\"{}\"", super::paint::exact_matrix(m)) };
        // Enlarged text space takes more decimals, so the path, the type's sizes and spacing and its
        // `dy` and `dx` are as close as at the file's precision in the document.
        let decimals = self.decimals;
        self.decimals = decimals.saturating_add(scale.map_or(0, |s| s.extra_decimals));
        let d = self.path_d(path, to_user);
        self.def(1, &format!("<path id=\"{pid}\" d=\"{d}\"/>"));
        // Gradients span the laid-out text.
        let mut again = None;
        let lay = handed(t, lay, &mut again);
        self.note_fonts(t, lay);
        // The styles the layout draws the text in: Dynamic Text scales its sizes, leading and baseline shifts.
        let fitted = (lay.fit_scale != 1.0).then(|| vectorcraft_text::scaled(t, lay.fit_scale));
        let drawn = fitted.as_ref().unwrap_or(t);
        let space = (lay.bounds, to_user);
        let Some(first_run) = drawn.runs.iter().find(|r| !r.text.is_empty()) else {
            self.decimals = decimals;
            return;
        };
        let outer_xf = self.outer_xf;
        if !moved {
            self.outer_xf = outer_xf * m;
        }
        // The canvas draws no underline or strikethrough on a path, so there are no lines to measure.
        let separate = t.source_spacing_in_use().is_some_and(|spacing| spacing.separate);
        let mut base = self.char_props(&first_run.style, space, None, separate);
        // As for straight text, decorations belong to individual runs, not their ancestor.
        base.retain(|(k, _)| !k.starts_with("text-decoration"));
        let mut props = base.clone();
        self.paint_order(&mut props);
        let (from, to) = t.kind.path_span().unwrap_or((start, 1.0));
        // Type on an open path may start before the path: a negative `startOffset`, and a reader
        // does not draw the characters before the path's start, as the layout does not.
        let from = t.kind.path_text_start().unwrap_or(from);
        // The anchor sits where the layout aligns the line within its span. A reader anchors the
        // line's whole advance, the tracking after its last character too, which the layout leaves
        // out: the anchor of a line that fits is the middle or the end of that advance from where
        // the layout starts it. Type that overflows keeps the middle or the end of its span.
        let len = craft_geom::ArcPath::new(path).len();
        let laid = |share: f64, span: f64| match (lay.path_start, lay.path_fill) {
            (Some(s), Some((w, _))) if !lay.overflow && len > 0.0 && (s + share * w).is_finite() => (s + share * w) / len,
            _ => span,
        };
        let justify = path_justify(t, lay);
        let at = match justify {
            Justify::Center | Justify::JustifyCenter => {
                props.push(("text-anchor", "middle".into()));
                laid(0.5, (from + to) / 2.0)
            }
            Justify::Right | Justify::JustifyRight => {
                props.push(("text-anchor", "end".into()));
                laid(1.0, to)
            }
            _ => from,
        };
        // A closed path's span runs past its start point; `startOffset` can't, so it is counted from
        // the turn the line starts in, and wrapped when the anchor is past that turn. A line that
        // ends at the path's end keeps its end there, and one that starts there starts at 0. On an
        // open path the tracking can take the anchor past the path's end.
        let at = if path.is_closed() {
            let at = at - turns_before(lay, len);
            if (-SAME_TURN..=1.0 + SAME_TURN).contains(&at) { at.clamp(0.0, 1.0) } else { at.rem_euclid(1.0) }
        } else {
            at
        };
        props.extend(css::transparency(n));
        let a = self.attrs(&props);
        // On a closed path the offset is written as closely as `stays_on_closed_path` judges the
        // line, so rounding takes no glyph's middle past the path's end.
        let offset = fmt_num(at * 100.0, if path.is_closed() { 8 } else { 3 });
        if self.tiny() {
            self.warn("SVG Tiny 1.2 has no type on a path: viewers limited to it leave the type out");
        }
        let mut s = format!("<text{id}{tr} xml:space=\"preserve\"{a}><textPath xlink:href=\"#{pid}\" startOffset=\"{offset}%\">");
        let plain = drawn.plain_text();
        // The space before the first character (`kerningBefore`) moves the text along the path.
        let mut before = vectorcraft_text::line_start_space(&plain, 0, &first_run.style, false);
        // The baseline shift the current text position carries.
        let mut shift = 0.0;
        let mut left = path_text_len(justify, &plain);
        let written = drawn.runs.iter().map(|run| {
            let text = run.text.get(..left.min(run.text.len())).unwrap_or_default();
            left -= text.len();
            (run, text)
        });
        for (run, text) in written.filter(|(_, text)| !text.is_empty()) {
            self.note_sources(&run.style.fill, &run.style.fill_source_inks);
            let run_props = self.char_props(&run.style, space, None, separate);
            let typed = text.chars().map(|c| if c == '\n' { ' ' } else { c });
            let shown = typed.map(|c| shown_text(c.encode_utf8(&mut [0; 4]), &run.style));
            for (text, unspaced) in capital_pieces(shown, &run.style) {
                let mut diff = run_diff(&base, spaced_props(run_props.clone(), unspaced));
                diff.extend(direction_props(&run.style));
                let mut a = self.attrs(&diff);
                write_run_language(&mut a, &run.style);
                let text = xml_text(&text);
                // As for straight text, only a run with characters in the file carries the space and its shift.
                if !text.is_empty() {
                    let before = std::mem::take(&mut before);
                    if before != 0.0 && before.is_finite() {
                        a.push_str(&format!(" dx=\"{}\"", self.num(before)));
                    }
                    a.push_str(&self.shift_dy(&mut shift, run.style.baseline_shift));
                }
                s.push_str(&format!("<tspan{a}>{text}</tspan>"));
            }
        }
        s.push_str("</textPath></text>");
        (self.outer_xf, self.decimals) = (outer_xf, decimals);
        self.line(&s);
        self.aligned_char_strokes(t, lay);
    }
}

fn uses_retained_boundaries(db: &FontDb, text: &TextObject, layout: &vectorcraft_text::TextLayout) -> bool {
    use vectorcraft_text::{FILE_DISCRETIONARY_LIGATURE, FILE_LIGATURE, FILE_NO_LIGATURE};
    let mut svg_text = text.clone();
    for run in &mut svg_text.runs {
        run.style.features.retain(|tag| !matches!(tag.as_str(), FILE_LIGATURE | FILE_NO_LIGATURE | FILE_DISCRETIONARY_LIGATURE));
    }
    let svg = vectorcraft_text::layout(db, &svg_text);
    let geometry = |g: &vectorcraft_text::PositionedGlyph| (g.font_id, g.gid, g.byte, g.len, g.origin, g.advance);
    !layout.glyphs.iter().map(geometry).eq(svg.glyphs.iter().map(geometry))
}

/// The bytes of `plain`, the text of `t`, in each paragraph that a Standard composer sets, which leaves
/// complex scripts unshaped, each with the line break that ends it. In the order of the text.
fn standard_paragraphs(t: &TextObject, plain: &str) -> Vec<std::ops::Range<usize>> {
    let mut start = 0;
    let paragraphs = plain.split('\n').enumerate().map(|(i, text)| {
        let bytes = start..start + text.len() + 1;
        start = bytes.end;
        (i, bytes)
    });
    paragraphs.filter(|(i, _)| !t.para_at(*i).composer.shapes_complex_scripts()).map(|(_, bytes)| bytes).collect()
}

/// The printable character mapped to the hyphen glyph in its face, or none when it needs outlines.
fn drawn_hyphen(g: &vectorcraft_text::PositionedGlyph) -> Option<&'static str> {
    let face = FontDb::global().face_by_id(g.font_id)?;
    [("-", '-'), ("\u{2010}", '\u{2010}')].into_iter().find(|(_, c)| g.gid != 0 && face.glyph_for(*c) == g.gid).map(|(text, _)| text)
}

/// Whether `g`, a glyph of no list marker, is a hyphen the layout added whose face maps neither printable
/// hyphen to it. Justified Arabic type also adds glyphs: the tatweels (U+0640) of a kashida. A face that
/// gives its soft hyphen the tatweel's glyph doesn't tell the two apart, so that glyph counts as a hyphen.
fn lacks_printable_hyphen(g: &vectorcraft_text::PositionedGlyph) -> bool {
    let maps = |c| FontDb::global().face_by_id(g.font_id).is_some_and(|face| face.glyph_for(c) == g.gid);
    g.len == 0 && g.gid != 0 && drawn_hyphen(g).is_none() && (maps('\u{ad}') || !maps('\u{640}'))
}

/// The characters `text` is drawn as: mapped digits, capitals for All Caps, and no soft hyphens.
fn shown_text(text: &str, st: &CharStyle) -> String {
    let shown: String = text.chars().filter(|c| *c != '\u{ad}').map(|c| st.digits.map(c)).collect();
    if st.all_caps { shown.to_uppercase() } else { shown }
}

/// Does style `st` draw capitals for All Caps with tracking or manual kerning after each character?
fn tracked_capitals(st: &CharStyle) -> bool {
    st.all_caps && st.tracking + st.kerning.unwrap_or(0.0) != 0.0
}

/// The byte of `shown`, what one character in style `st` is shown as, at which the last of its
/// capitals starts, when tracked All Caps shows the character as several (`ß` as `SS`). The layout
/// adds the tracking and manual kerning once, after them all, and a reader adds `letter-spacing`
/// after each of them, so those before the last are written without it. `None` for other characters.
fn last_capital(shown: &str, st: &CharStyle) -> Option<usize> {
    if !tracked_capitals(st) {
        return None;
    }
    shown.char_indices().rev().find(|(_, c)| !vectorcraft_text::is_mark(*c)).map(|(at, _)| at).filter(|at| *at > 0)
}

/// What the characters `shown` (each as [`shown_text`] gives it) of type in style `st` are written
/// as: the text of each `<tspan>`, and whether that is without letter spacing ([`last_capital`]).
/// Characters that show nothing give one empty text.
fn capital_pieces(shown: impl Iterator<Item = String>, st: &CharStyle) -> Vec<(String, bool)> {
    let mut out = vec![];
    let mut piece = String::new();
    for character in shown {
        let whole = ("", character.as_str());
        let (before, rest) = last_capital(&character, st).and_then(|at| character.split_at_checked(at)).unwrap_or(whole);
        if !before.is_empty() {
            out.push((std::mem::take(&mut piece), false));
            out.push((before.to_string(), true));
        }
        piece.push_str(rest);
    }
    out.push((piece, false));
    if out.len() > 1 {
        out.retain(|(text, _)| !text.is_empty());
    }
    out
}

/// `props`, those of a run, for a segment of it: without letter spacing when it is `unspaced`.
fn spaced_props(mut props: Props, unspaced: bool) -> Props {
    if unspaced {
        props.retain(|(k, _)| *k != "letter-spacing");
    }
    props
}

/// Does a character style scale its glyphs by different amounts across and up? The font size carries
/// the Vertical Scale, so equal scales need nothing more.
fn uneven_scale(st: &CharStyle) -> bool {
    (st.h_scale - st.v_scale).abs() > 1e-9
}

/// Does a character style stroke inside or outside its glyphs (not centred)?
fn aligned(st: &CharStyle) -> bool {
    st.has_stroke() && st.stroke_align != StrokeAlign::Center
}

#[derive(Clone, Copy)]
struct StrokeScale {
    /// How much the group's transform enlarges what is in it.
    stretch: f64,
    /// How strokes on glyph outlines are outlined. `None` for type scaled evenly to a smaller size,
    /// whose strokes are planned as any others.
    outline_scale: Option<OutlineScale>,
    extra_decimals: u8,
    /// [`Writer::group_xf`] in the group the type is written in.
    group_xf: Affine,
}

/// How many more decimals coordinates take where `xf` enlarges them.
pub(super) fn extra_decimals(xf: Affine) -> u8 {
    let [a, b, c, d, ..] = xf.as_coeffs();
    // Each local coordinate is rounded independently. Both errors can add in the same
    // document-space direction, so use the largest absolute row sum of the transform.
    let coordinate_scale = (a.abs() + c.abs()).max(b.abs() + d.abs());
    coordinate_scale.log10().ceil().max(0.0) as u8
}

/// Translation, rotation and reflection preserve both stroke weight and dash lengths.
fn stroke_scale(xf: Affine) -> Option<StrokeScale> {
    const EPS: f64 = 1e-9;
    let [a, b, c, d, ..] = xf.as_coeffs();
    let (x, y, dot) = (a.hypot(b), c.hypot(d), a * c + b * d);
    if !xf.is_finite() || ((x - 1.0).abs() <= EPS && (y - 1.0).abs() <= EPS && dot.abs() <= EPS) {
        return None;
    }
    let length = x.max(y);
    let even = !(x == 0.0 || y == 0.0 || (x - y).abs() > EPS * length || dot.abs() > EPS * length * length);
    let scale = a.hypot(c).max(b.hypot(d));
    let scale = if scale.is_finite() { scale } else { 1.0 };
    let outline_scale = (!even || scale > 1.0).then_some(OutlineScale { scale, even });
    let stretch = vectorcraft_doc::image_quad::max_stretch(xf);
    Some(StrokeScale { stretch, outline_scale, extra_decimals: extra_decimals(xf), group_xf: xf })
}

#[cfg(test)]
thread_local! {
    /// Tests: each type writer lays `t` out again ([`handed`]) instead of drawing the layout it is
    /// handed, so a test can compare the two. The first writer of type written without a group
    /// still draws the layout it is handed ([`DRAW_HANDED`]), so each object is laid out where it
    /// is drawn.
    static LAY_OUT_AGAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tests: the next type writer draws the layout it is handed, with [`LAY_OUT_AGAIN`] too.
    static DRAW_HANDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The layout a type writer draws: `lay`, the layout of `t` it is handed. In tests that ask for it,
/// `t` laid out again, kept in `again`.
fn handed<'a>(
    t: &TextObject,
    lay: &'a vectorcraft_text::TextLayout,
    again: &'a mut Option<vectorcraft_text::TextLayout>,
) -> &'a vectorcraft_text::TextLayout {
    #[cfg(test)]
    let lay = {
        let draw_handed = DRAW_HANDED.with(|d| d.replace(false));
        if LAY_OUT_AGAIN.with(std::cell::Cell::get) && !draw_handed { &*again.insert(vectorcraft_text::layout(FontDb::global(), t)) } else { lay }
    };
    #[cfg(not(test))]
    let _ = (t, again);
    lay
}

/// Two places on a closed path, as shares of its length, are the same within this.
const SAME_TURN: f64 = 1e-9;

/// How many whole turns of its closed path, `len` long, lie before the start of the line of type
/// laid out as `lay`: 1 when its alignment starts it at the path's start again or past it, else 0.
fn turns_before(lay: &vectorcraft_text::TextLayout, len: f64) -> f64 {
    lay.path_start.map(|s| (s / len + SAME_TURN).floor()).filter(|n| n.is_finite()).unwrap_or(0.0)
}

/// Does the line of type laid out as `lay` on the closed path `path` stay between the path's start
/// and its end, in the turn it starts in? A line that does not runs on past the path's start.
/// Negative tracking or kerning can take a line past either and back, and can leave a glyph whose
/// middle is past the path's end an advance that ends before it, so each glyph is looked at.
fn stays_on_closed_path(path: &PathData, lay: &vectorcraft_text::TextLayout) -> bool {
    let len = craft_geom::ArcPath::new(path).len();
    // A path with no length draws no type.
    let Some(start) = lay.path_start else { return lay.glyphs.is_empty() };
    let turns = turns_before(lay, len);
    let on_path = |at: f64| (-SAME_TURN..=1.0 + SAME_TURN).contains(&(at / len - turns));
    let mut pen = start;
    on_path(pen)
        && lay.glyphs.iter().all(|g| {
            let middle = pen + g.width_start + g.width * 0.5;
            pen += g.advance;
            on_path(middle) && on_path(pen)
        })
}

/// Does type on a path `t`, laid out as `lay`, hang glyphs outside its brackets? It does when
/// Optical Margin Alignment or its first paragraph's Roman Hanging Punctuation is on and its
/// glyphs sit elsewhere with both off.
fn hangs_on_path(t: &TextObject, lay: &vectorcraft_text::TextLayout) -> bool {
    if !t.optical_margin && !t.para_at(0).roman_hanging {
        return false;
    }
    let mut flush = t.clone();
    flush.optical_margin = false;
    let mut styles = flush.paragraph_styles();
    for p in &mut styles {
        p.roman_hanging = false;
    }
    flush.set_paragraph_styles(styles);
    let flush = vectorcraft_text::layout(FontDb::global(), &flush);
    lay.glyphs.len() != flush.glyphs.len() || lay.glyphs.iter().zip(&flush.glyphs).any(|(a, b)| a.origin != b.origin)
}

/// The `direction` and `unicode-bidi` of a `<tspan>` of characters in style `st`: an embedding in
/// its Character Direction, and nothing without one. Each `<tspan>` of characters with a direction
/// carries them. The `<text>` carries only the base direction of right-to-left type
/// ([`Writer::bidi_text`]).
fn direction_props(st: &CharStyle) -> Props {
    let Some(d) = st.char_direction else { return Props::new() };
    let direction = if d == vectorcraft_doc::ParaDirection::RightToLeft { "rtl" } else { "ltr" };
    vec![("direction", direction.into()), ("unicode-bidi", "embed".into())]
}

/// SVG 2 §5.11.3: a run's language is an XML attribute in every SVG styling mode.
fn write_run_language(attrs: &mut String, st: &CharStyle) {
    if let Some(language) = &st.language {
        attrs.push_str(&format!(" xml:lang=\"{}\"", xml_attr_escape(language)));
    }
}

/// What the `<tspan>` of a run whose properties are `run` sets over its `<text>`'s `base`: the
/// properties that differ, and the initial value of each one `base` sets and the run doesn't.
fn run_diff(base: &Props, run: Props) -> Props {
    let reset: Props =
        base.iter().filter(|(k, _)| !run.iter().any(|(r, _)| r == k)).filter_map(|(k, _)| initial_value(k).map(|v| (*k, v.to_string()))).collect();
    // Keep the family list and face attribute together when either changes: import reads the
    // attribute of the element that gives the list, so a run without one gives its list again.
    let recorded = |props: &Props| props.iter().any(|kv| kv.0 == FACE);
    let names_changed = (recorded(base) && !recorded(&run)) || run.iter().any(|kv| matches!(kv.0, "font-family" | FACE) && !base.contains(kv));
    run.into_iter().filter(|kv| !base.contains(kv) || (names_changed && matches!(kv.0, "font-family" | FACE))).chain(reset).collect()
}

/// The initial value of an inherited property a run may leave unset (decorations can't be undone
/// on a `<tspan>`).
fn initial_value(k: &str) -> Option<&'static str> {
    Some(match k {
        "font-weight" | "font-style" | "font-stretch" | "font-feature-settings" | "font-variation-settings" => "normal",
        "stroke" | "stroke-dasharray" => "none",
        "fill-opacity" | "stroke-width" | "stroke-opacity" => "1",
        "stroke-linecap" => "butt",
        "stroke-linejoin" => "miter",
        "stroke-miterlimit" => "4",
        "stroke-dashoffset" | "letter-spacing" => "0",
        "font-kerning" | "font-optical-sizing" => "auto",
        _ => return None,
    })
}

/// How closely stroke outlines that clip an image follow the stroke (points).
pub(super) const OUTLINE_TOLERANCE: f64 = 0.01;

/// What the lines of one `<text>` share.
#[derive(Clone)]
struct TextBase {
    /// The `<text>` element's character properties, which each `<tspan>` differs from.
    props: Props,
    /// The text's layout bounds and the map from text space to user space (character paints).
    space: (Rect, Affine),
    /// Whether the source layout disables ligatures.
    separate: bool,
    /// Lines anchored at their centre or right end (`text-anchor`), positioned once each.
    anchored: bool,
}

/// One laid-out line: its alignment ([`line_justify`]) and its segments.
struct Line {
    justify: Justify,
    segs: Vec<Segment>,
}

/// The alignment `justify` of the paragraph of `line`, with [`Justify::Auto`] resolved to the side
/// the paragraph's direction aligns it to.
fn line_justify(justify: Justify, line: &vectorcraft_text::LineInfo) -> Justify {
    match justify {
        Justify::Auto if line.para_rtl => Justify::Right,
        Justify::Auto => Justify::Left,
        justify => justify,
    }
}

/// [`line_justify`] of the one line of `t`, type on a path laid out as `lay`, which its first
/// paragraph aligns.
fn path_justify(t: &TextObject, lay: &vectorcraft_text::TextLayout) -> Justify {
    let justify = t.para_at(0).justify;
    lay.lines.first().map_or(justify, |line| line_justify(justify, line))
}

/// How many bytes of `plain`, the text of type on a path with the alignment `justify`, its `<textPath>`
/// holds. It has a space for each paragraph break, for which the layout leaves no room, so a line that is
/// anchored at its middle or its end is written without the breaks that end the text.
fn path_text_len(justify: Justify, plain: &str) -> usize {
    match justify {
        Justify::Center | Justify::JustifyCenter | Justify::Right | Justify::JustifyRight => plain.trim_end_matches('\n').len(),
        _ => plain.len(),
    }
}

/// Characters of one style on one line, written as one `<tspan>`.
struct Segment {
    /// Index into `TextObject::runs`.
    run: usize,
    /// Where a reader starts drawing the segment (text space; `y` is the baseline).
    x: f64,
    y: f64,
    text: String,
    /// The width a reader gives the segment (tracking included). On a line that is justified, set
    /// with Mojikumi or spaced by the layout ([`layout_spaces`]) (unless `fewer`), that is the width
    /// without that spacing ([`reader_advances`]), for horizontally scaled type also without its last
    /// character's kerning against the character after it ([`end_segment`]); elsewhere, the laid-out width.
    advance: f64,
    /// The next segment needs its own position (after a tab, a word space of a justified line, or
    /// the next segment starts with a character the layout draws elsewhere than a reader would).
    brk: bool,
    /// The turned pen's offset from the baseline, including baseline shift.
    turn_dy: Option<f64>,
    /// Glyph Scaling of the segment's one glyph (Justification…), which a reader stretches it to
    /// (`textLength`); 1 for other segments.
    scale: f64,
    /// How much wider than the repeat mark the canvas draws the character the mark is drawn as
    /// (Kurikaeshi Moji Shori), which a reader stretches it to (`textLength`); 0 for other segments.
    repeat_widen: f64,
    /// A list marker's characters and tab, written in
    /// [`vectorcraft_doc::text::ParaList::marker_style`] of the run's style.
    marker: bool,
    /// What the canvas draws the run's underline and strikethrough on the line by.
    lines: Option<LinesBy>,
    /// Whether the segment is written without letter spacing: the capitals before the last one that
    /// All Caps shows a character as ([`last_capital`]).
    unspaced: bool,
    /// The characters of `text` that [`Self::split_capitals`] gives segments of their own.
    capitals: Vec<Capitals>,
}

/// Where a [`Segment`] has the capitals of a character that All Caps shows as several
/// ([`last_capital`]): the bytes of its text at which the first and the last of them start, and
/// where the canvas draws the two.
struct Capitals {
    first: usize,
    last: usize,
    x: f64,
    last_x: f64,
}

impl Capitals {
    /// The capitals of the character `src` in style `st`, the first of `glyphs` (those from it on),
    /// which starts at `x`. `None` for a character with one capital, for a cluster of several
    /// characters and where the capitals don't have a glyph each.
    fn of(glyphs: &[vectorcraft_text::PositionedGlyph], src: &str, st: &CharStyle, x: f64) -> Option<Self> {
        let typed = |c: &char| *c != '\u{ad}' && !vectorcraft_text::is_mark(*c);
        if !tracked_capitals(st) || src.chars().filter(typed).count() != 1 {
            return None;
        }
        let shown = shown_text(src, st);
        let last = last_capital(&shown, st)?;
        let first = glyphs.first()?;
        if glyphs.iter().take_while(|g| g.len > 0 && g.byte == first.byte).count() != shown.chars().count() {
            return None;
        }
        let at = glyphs.get(shown.get(..last)?.chars().count())?;
        Some(Self { first: 0, last, x, last_x: x + at.origin.x - first.origin.x })
    }

    /// These capitals after `len` more bytes of text.
    fn after(self, len: usize) -> Self {
        Self { first: self.first + len, last: self.last + len, ..self }
    }
}

/// What the underline and strikethrough of a run on a line are drawn by: the [`FontFace::id`] of the
/// run's first glyph there, and the height of that glyph's pen. That has its Baseline Shift, and not
/// how far the font moves a mark from its letter.
type LinesBy = (u32, f64);

impl Segment {
    /// The underline and strikethrough of the segment in style `st`, from the segment's own baseline.
    /// `None` when it has neither, and for turned characters, whose lines the canvas draws as thick and
    /// as far off as the first one's turn makes them.
    fn decoration_metrics(&self, st: &CharStyle) -> Option<DecorationMetrics> {
        let (font, height) = self.lines.filter(|_| (st.underline || st.strikethrough) && st.rotation == 0.0)?;
        let mut lines = FontDb::global().face_by_id(font)?.decoration_metrics();
        let em = st.size * st.v_scale / 100.0;
        if em > 0.0 {
            lines.underline_offset += (height - (self.y - st.baseline_shift)) / em;
        }
        Some(lines)
    }

    /// The segment as those it is written as: the capitals before the last of each of
    /// [`Self::capitals`] are in one without letter spacing, and the last one starts another. Some
    /// can be empty.
    fn split_capitals(mut self) -> Vec<Self> {
        let capitals = std::mem::take(&mut self.capitals);
        if capitals.is_empty() {
            return vec![self];
        }
        let text = std::mem::take(&mut self.text);
        // Where each part starts, in the text and on the line, and whether it is without spacing.
        let mut starts = vec![(0, self.x, false)];
        starts.extend(capitals.iter().flat_map(|c| [(c.first, c.x, true), (c.last, c.last_x, false)]));
        let end = (text.len(), self.x + self.advance * self.scale);
        let ends = starts.iter().skip(1).map(|&(at, x, _)| (at, x)).chain([end]);
        let part = |(&(from, x, unspaced), (to, until)): (&(usize, f64, bool), (usize, f64))| Self {
            x,
            text: text.get(from..to).unwrap_or_default().to_string(),
            advance: (until - x) / self.scale,
            brk: self.brk && to == text.len(),
            unspaced,
            capitals: vec![],
            ..self
        };
        starts.iter().zip(ends).map(part).collect()
    }
}

/// For each glyph of line `line` of `lay`, what its underline and strikethrough are drawn by.
/// [`vectorcraft_text::decorations`] draws one of each for the glyphs of one run in a row, a list
/// marker's apart, by the first of them.
fn lines_by(lay: &vectorcraft_text::TextLayout, line: &vectorcraft_text::LineInfo) -> Vec<LinesBy> {
    let mut row: Option<(usize, bool, LinesBy)> = None;
    let mut out = Vec::with_capacity(line.glyph_end.saturating_sub(line.glyph_start));
    for (k, g) in lay.glyphs.get(line.glyph_start..line.glyph_end).unwrap_or_default().iter().enumerate() {
        let marker = lay.marker_of(line.glyph_start + k).is_some();
        let by = row.filter(|(run, m, _)| (*run, *m) == (g.run, marker)).map_or((g.font_id, (g.xf * g.pivot).y), |(.., by)| by);
        row = Some((g.run, marker, by));
        out.push(by);
    }
    out
}

/// How far a reader may draw a character from where the layout draws it before the character is
/// given its own position (points).
const PLACE_TOLERANCE: f64 = 1e-6;

/// Kurikaeshi Moji Shori: the character glyph `i` of `lay` shows when the layout drew a repeat mark
/// as the character it repeats ([`vectorcraft_text::TextLayout::repeat_marks`]), or None.
fn shown_repeat(lay: &vectorcraft_text::TextLayout, i: usize, g: &vectorcraft_text::PositionedGlyph) -> Option<char> {
    if lay.repeat_marks.is_empty() || g.len == 0 || lay.marker_text(i).is_some() {
        return None;
    }
    // The marks are in text order, one per line.
    let at = lay.repeat_marks.binary_search_by_key(&g.byte, |&(byte, _)| byte).ok()?;
    lay.repeat_marks.get(at).map(|&(_, c)| c)
}

/// Kurikaeshi Moji Shori: how much wider than repeat mark `cluster` the canvas draws glyph `g`, the
/// character the mark is drawn as in the mark's place (text space), or 0 when the face or the
/// mark's glyph is not found.
fn repeat_widen(g: &vectorcraft_text::PositionedGlyph, cluster: &str) -> f64 {
    let Some(face) = FontDb::global().face_by_id(g.font_id) else { return 0.0 };
    // ゝ or ヽ with a combining voicing mark is drawn as one glyph, the voiced mark's.
    let mark = match cluster {
        "ゝ\u{3099}" => 'ゞ',
        "ヽ\u{3099}" => 'ヾ',
        _ => match cluster.chars().next() {
            Some(c) => c,
            None => return 0.0,
        },
    };
    let mark_gid = face.glyph_for(mark);
    if mark_gid == 0 {
        return 0.0;
    }
    // Font units along the baseline → text space (size, Horizontal Scale and Glyph Scaling).
    let [a, b, ..] = g.xf.as_coeffs();
    let widen = (face.advance(g.gid) - face.advance(mark_gid)) * a.hypot(b);
    if widen.is_finite() { widen } else { 0.0 }
}

/// The laid-out lines of `t` as segments: a new segment at every style change, after tabs and,
/// on justified lines, after each word space (unless `fewer`). The text comes from the clusters
/// the layout placed: soft hyphens draw nothing, a line broken by hyphenation ends in its drawn hyphen, all
/// caps are upper case. Unless `fewer`, a line that is justified or composed with Mojikumi also
/// starts a new segment at each character the layout draws elsewhere than a reader continuing
/// the segment would ([`reader_advances`]): a Justify All line's letter gaps, the gaps between
/// the characters of a justified Japanese line, and the spacing Mojikumi changes. Mojikumi in type
/// without characters it spaces ([`vectorcraft_text::TextLayout::mojikumi_applies`]) needs no look at a
/// reader's advances, unless a character is scaled unevenly, turned or has space before it. Type the layout
/// spaces itself ([`layout_spaces`]) does so on every line, its list markers included. Text with Insert
/// Aki or Tsume does so on every line, with `fewer` too.
fn text_lines(t: &TextObject, lay: &vectorcraft_text::TextLayout, fewer: bool) -> Vec<Line> {
    let plain = t.plain_text();
    let mut lines = Vec::with_capacity(lay.lines.len());
    let (mut kerned, mut unkerned) = (None, None);
    // Insert Aki and Tsume move characters from where a reader draws them, with `fewer` too.
    let aki = t.runs.iter().any(|r| r.style.aki_left != 0.0 || r.style.aki_right != 0.0 || r.style.tsume != 0.0);
    let own_spacing = !fewer && layout_spaces(t, lay);
    let spaced_markers = lay.markers.iter().filter(|m| own_spacing && layout_spaces_marker(t, lay, m));
    let marker_chars: HashMap<usize, &str> = spaced_markers.filter_map(|m| marker_characters(t, lay, m)).flatten().collect();
    // Mojikumi, which new type always has, spaces only Japanese characters. Other type needs a reader's
    // advances only where its characters are stretched, turned or moved along the line.
    let placed = |st: &CharStyle| uneven_scale(st) || st.rotation != 0.0 || st.kerning_before != 0.0;
    let mojikumi_places = !fewer && (lay.mojikumi_applies(&plain) || t.runs.iter().any(|r| placed(&r.style)));
    for line in &lay.lines {
        let drawn_by = lines_by(lay, line);
        let para = plain.as_bytes().get(..line.start).map_or(0, |b| b.iter().filter(|&&c| c == b'\n').count());
        let style = t.para_at(para);
        let split_words = !fewer && !matches!(style.justify, Justify::Auto | Justify::Left | Justify::Center | Justify::Right);
        // Each cluster's advance and drawing offset as a reader gives them, by its byte offset.
        // Justification…'s Desired word and letter spacing and glyph scaling move characters from
        // where a reader draws them, on every line (Block's word gap among them).
        let spaced = !fewer && !t.layout_justification(style).desired_is_default();
        let mojikumi = mojikumi_places && (!style.mojikumi.is_none() || style.mojikumi_roman_spacing() != (0, 0));
        let reader = if aki || split_words || spaced || own_spacing || mojikumi {
            Some(&*kerned.get_or_insert_with(|| reader_advances(t, lay, true)))
        } else {
            None
        };
        // Where a reader draws the next character of the last segment, and the byte offset and
        // reader's advance of the last segment's last cluster.
        let mut pen = 0.0;
        let mut tail = None;
        let mut segs: Vec<Segment> = Vec::new();
        let mut cluster = None;
        // A list marker's glyphs write its characters and then a tab (glyph `i` of the layout).
        let source = |i: usize, g: &vectorcraft_text::PositionedGlyph| {
            marker_chars
                .get(&i)
                .copied()
                .or_else(|| lay.marker_text(i))
                .unwrap_or_else(|| if g.len == 0 { drawn_hyphen(g).unwrap_or("-") } else { plain.get(g.byte..g.byte + g.len).unwrap_or("") })
        };
        let mut glyphs = lay.glyphs.get(line.glyph_start..line.glyph_end).unwrap_or_default();
        // Spaces where the line wrapped (it doesn't end its paragraph) don't belong to the line.
        if plain.get(line.end..).is_some_and(|rest| !rest.is_empty() && !rest.starts_with('\n')) {
            while let Some((_, rest)) =
                glyphs.split_last().filter(|(g, rest)| source(line.glyph_start + rest.len(), g).chars().all(|c| c.is_whitespace() && c != '\t'))
            {
                glyphs = rest;
            }
        }
        let mut after_inline = false;
        for (k, g) in glyphs.iter().enumerate() {
            let Some(run) = t.runs.get(g.run) else { continue };
            // A list marker before an inline graphic is in the graphic's run, and is text.
            if run.inline.is_some() && lay.marker_of(line.glyph_start + k).is_none() {
                // An inline graphic (written as art): the text after it is placed anew.
                if let Some(last) = segs.last_mut() {
                    last.brk = true;
                }
                after_inline = true;
                cluster = None;
                continue;
            }
            // The cluster as a reader sets it (a hyphen the layout adds is set as laid out).
            let set = reader.and_then(|r| r.get(&g.byte)).filter(|_| g.len > 0);
            if g.len > 0 && cluster == Some(g.byte) {
                // Another glyph of the same cluster (a reader's advance covers the whole cluster).
                if let Some(last) = segs.last_mut().filter(|_| set.is_none()) {
                    last.advance += g.advance;
                    pen += g.advance;
                }
                continue;
            }
            // A glyph that stands for no character (a list marker before the paragraph's first
            // character) starts no cluster.
            cluster = (g.len > 0).then_some(g.byte);
            let turned = (g.len > 0 || lay.marker_of(line.glyph_start + k).is_none())
                && run.style.rotation != 0.0
                && !lay.vertical
                && source(line.glyph_start + k, g)
                    .chars()
                    .next()
                    .is_some_and(|c| !c.is_control() && c != '\u{2028}' && !vectorcraft_text::is_format_control(c));
            let (mut advance, mut x) = match set {
                Some(&(advance, offset)) => {
                    // A glyph the layout draws before its pen (Mojikumi) starts that much earlier.
                    let x = g.xf.translation().x - offset;
                    (advance, if (x - g.origin.x).abs() > PLACE_TOLERANCE { x } else { g.origin.x })
                }
                // The space before a line's first character (`kerningBefore`) is in its advance and
                // moves it along the line: a reader sets it that far along, without it. (Shrink
                // Text to Fit scales it with the sizes.)
                None if !lay.vertical && !g.rtl && g.len > 0 && run.style.kerning_before != 0.0 => {
                    let before = vectorcraft_text::line_start_space(&plain, g.byte, &run.style, false) * lay.fit_scale;
                    let before = if before.is_finite() { before } else { 0.0 };
                    (g.advance - before, g.origin.x + before)
                }
                None if own_spacing && g.len == 0 => (added_advance(t, g, &run.style, lay, line.glyph_start + k), g.origin.x),
                None => (g.advance, g.origin.x),
            };
            let repeat = shown_repeat(lay, line.glyph_start + k, g);
            let src: String = match repeat {
                Some(c) => c.to_string(),
                None => source(line.glyph_start + k, g).to_string(),
            };
            let widen = if repeat.is_some() { repeat_widen(g, source(line.glyph_start + k, g)) } else { 0.0 };
            let piece = shown_text(&src, &run.style);
            // The character a repeat mark is drawn as takes the mark's width on the canvas, which a
            // reader does not know: the text after it is placed anew.
            let brk = turned || piece == "\t" || (split_words && !piece.is_empty() && piece.chars().all(char::is_whitespace)) || repeat.is_some();
            // A glyph Glyph Scaling widens or narrows is a segment of its own, stretched to its width.
            let scale = if reader.is_some() && (g.scale - 1.0).abs() > 1e-9 && g.scale.is_finite() { g.scale } else { 1.0 };
            let turn_dy = if turned {
                let at = g.xf * g.pivot;
                x = at.x;
                if g.len == 0 {
                    // A hyphen the layout adds: its own width, without the cell it turns in.
                    if let Some(face) = vectorcraft_text::FontDb::global().face_by_id(g.font_id) {
                        advance = face.advance(g.gid) * (g.xf * g.unturned).as_coeffs()[0];
                    }
                } else if uneven_scale(&run.style)
                    && let Some(&(width, _)) = unkerned.get_or_insert_with(|| reader_advances(t, lay, false)).get(&g.byte)
                {
                    advance = width;
                }
                Some(at.y - g.origin.y)
            } else {
                None
            };
            let y = g.origin.y;
            let fresh = std::mem::take(&mut after_inline) || turned || scale != 1.0 || segs.last().is_some_and(|last| last.scale != 1.0);
            let marker = lay.marker_of(line.glyph_start + k).is_some();
            // The layout draws the character elsewhere than a reader continuing the line would. A marker's
            // glyph without characters of its own is part of the marker, which its first glyph writes whole.
            let moved = reader.is_some()
                && !(marker && piece.is_empty())
                && segs.last().is_some_and(|last| (x - pen).abs() > PLACE_TOLERANCE || (g.origin.y - last.y).abs() > PLACE_TOLERANCE);
            pen = x + advance;
            // A glyph at another height starts a segment: Character Alignment moves a run's characters
            // by the face that draws each, and not the hyphen where a line breaks.
            let level = segs.last().is_none_or(|last| (g.origin.y - last.y).abs() <= PLACE_TOLERANCE);
            // A list marker is a segment of its own, and so is the text after it. In horizontally
            // scaled type a tab is a segment apart from the characters before it, so a reader
            // stretching those characters to their width (`textLength`) stretches them alone.
            // A reader would kern the characters of a marker that the layout spaces itself.
            let apart = own_spacing && marker && !piece.is_empty() && piece != "\t";
            let tab_apart = piece == "\t" && (run.style.h_scale - run.style.v_scale).abs() > 1e-9;
            let capitals = Capitals::of(glyphs.get(k..).unwrap_or_default(), &src, &run.style, x);
            match segs.last_mut() {
                // The character a repeat mark is drawn as is a segment of its own, stretched to its width.
                Some(last)
                    if last.run == g.run
                        && !last.brk
                        && !fresh
                        && !moved
                        && !apart
                        && level
                        && last.marker == marker
                        && !tab_apart
                        && repeat.is_none() =>
                {
                    let start = last.text.len();
                    last.capitals.extend(capitals.map(|c| c.after(start)));
                    last.text.push_str(&piece);
                    last.advance += advance;
                    last.brk = brk;
                }
                last => {
                    if let Some(last) = last {
                        last.brk |= turned || moved || apart || last.marker != marker;
                        end_segment(last, tail, t, lay, &mut unkerned);
                    }
                    let lines = drawn_by.get(k).copied();
                    let capitals = Vec::from_iter(capitals);
                    segs.push(Segment {
                        run: g.run,
                        x,
                        y,
                        text: piece,
                        advance,
                        brk,
                        turn_dy,
                        scale,
                        repeat_widen: widen,
                        marker,
                        lines,
                        unspaced: false,
                        capitals,
                    });
                }
            }
            tail = set.filter(|_| !turned).map(|_| (g.byte, advance));
        }
        if let Some(last) = segs.last_mut() {
            end_segment(last, tail, t, lay, &mut unkerned);
        }
        let segs: Vec<Segment> = segs.into_iter().flat_map(Segment::split_capitals).filter(|s| !s.text.is_empty()).collect();
        if !segs.is_empty() {
            lines.push(Line { justify: line_justify(style.justify, line), segs });
        }
    }
    lines
}

/// Whether the layout spaces the characters of `t` by itself on every line, where a reader has only
/// the font's own widths and kerning: whole-point advances (System Layout on or Fractional Widths
/// off) and Optical kerning, which a kerning value replaces in all but the list markers.
fn layout_spaces(t: &TextObject, lay: &vectorcraft_text::TextLayout) -> bool {
    t.whole_widths().is_some()
        || t.runs.iter().any(|r| !r.text.is_empty() && layout_spaces_run(t, &r.style))
        || lay.markers.iter().any(|m| layout_spaces_marker(t, lay, m))
}

/// Whether the layout spaces the run's characters with whole-point advances or Optical kerning.
fn layout_spaces_run(t: &TextObject, st: &CharStyle) -> bool {
    t.whole_widths().is_some() || (st.optical_kerning && st.kerning.is_none())
}

/// [`layout_spaces`] for the characters of list marker `m`, which has no kerning value
/// ([`vectorcraft_doc::text::ParaList::marker_style`]).
fn layout_spaces_marker(t: &TextObject, lay: &vectorcraft_text::TextLayout, m: &vectorcraft_text::ListMarker) -> bool {
    let run = lay.glyphs.get(m.glyphs.start).and_then(|g| t.runs.get(g.run));
    t.whole_widths().is_some() || run.is_some_and(|r| r.style.optical_kerning)
}

/// Why type `t`, laid out as `lay` and written as `lines`, must be outlines when the layout spaces its
/// characters: placed one at a time, they would leave gaps or darken overlaps in an underline or
/// strikethrough, or lose the glyphs a list marker is drawn with. `None` when a reader draws it as the
/// layout does.
fn layout_spacing_outlines(t: &TextObject, lay: &vectorcraft_text::TextLayout, lines: &[Line]) -> Option<&'static str> {
    if !layout_spaces(t, lay) {
        return None;
    }
    if lines.iter().any(|line| breaks_decorations(t, line)) {
        return Some(
            "underlined or struck-through type with System Layout on, Fractional Widths off or Optical kerning is outlined to preserve its decoration bars",
        );
    }
    let joined = |m: &vectorcraft_text::ListMarker| layout_spaces_marker(t, lay, m) && marker_characters(t, lay, m).is_none();
    lay.markers.iter().any(joined).then_some(
        "type with joined letters in its list numbers and System Layout on, Fractional Widths off or Optical kerning is outlined to keep its look",
    )
}

/// The glyphs of list marker `m` (their places in `lay`), its tab left out, each with the character it
/// draws. `None` when a reader would not draw the characters with the same glyphs one at a time: the
/// font joins them or draws one by those beside it.
fn marker_characters<'a>(t: &TextObject, lay: &vectorcraft_text::TextLayout, m: &'a vectorcraft_text::ListMarker) -> Option<Vec<(usize, &'a str)>> {
    let glyphs: Vec<usize> = m.glyphs.clone().filter(|&j| j != m.tab).collect();
    let chars: Vec<&str> = m.text.char_indices().filter_map(|(at, c)| m.text.get(at..at + c.len_utf8())).collect();
    let alone = |(&j, c): (&usize, &&str)| {
        lay.glyphs.get(j).is_some_and(|g| {
            let mut shown = t.runs.get(g.run).map(|r| shown_text(c, &r.style)).unwrap_or_default();
            shown.pop().filter(|_| shown.is_empty()).zip(FontDb::global().face_by_id(g.font_id)).is_some_and(|(c, face)| face.glyph_for(c) == g.gid)
        })
    };
    (glyphs.len() == chars.len() && glyphs.iter().zip(&chars).all(alone)).then(|| glyphs.into_iter().zip(chars).collect())
}

/// Whether adjacent segments in `line` of `t` leave a gap or overlap in an underline or strikethrough
/// that continues across them. A reader draws each bar as far as its segment's own characters reach.
/// Overlapping bars can darken unless both fills are opaque solids. Tabs and inline graphics can
/// interrupt a bar.
fn breaks_decorations(t: &TextObject, line: &Line) -> bool {
    line.segs.windows(2).any(|pair| {
        let [a, b] = pair else { return false };
        if a.marker || b.marker || a.text.ends_with('\t') || b.text.starts_with('\t') {
            return false;
        }
        let runs = t.runs.get(a.run..=b.run).unwrap_or_default();
        let Some((first, last)) = runs.first().zip(runs.last()) else { return false };
        let (first, last) = (&first.style, &last.style);
        let continues = (first.underline && last.underline) || (first.strikethrough && last.strikethrough);
        if !continues || !layout_spaces_run(t, first) || runs.iter().any(|r| r.inline.is_some()) {
            return false;
        }
        let gap = b.x - (a.x + a.advance * a.scale);
        let opaque = |st: &CharStyle| matches!(st.fill, Paint::Solid { .. }) && st.fill_opacity >= 1.0;
        gap > PLACE_TOLERANCE || (gap < -PLACE_TOLERANCE && !first.fill.is_none() && !last.fill.is_none() && !(opaque(first) && opaque(last)))
    })
}

/// The advance a reader gives glyph `g`, glyph `i` of `lay`, that the layout adds in a run of style
/// `st`: its own width and, unless it is a list marker's
/// ([`vectorcraft_doc::text::ParaList::marker_style`]), the run's letter spacing. A marker's tab keeps
/// the gap it takes, and a marker written whole its laid-out width.
fn added_advance(t: &TextObject, g: &vectorcraft_text::PositionedGlyph, st: &CharStyle, lay: &vectorcraft_text::TextLayout, i: usize) -> f64 {
    match lay.marker_of(i) {
        Some(m) if i == m.tab || !layout_spaces_marker(t, lay, m) => g.advance,
        Some(_) => g.width,
        None => g.width + letter_spacing(st, lay),
    }
}

/// Ends segment `seg` of horizontally scaled type (or a glyph Glyph Scaling scales), which a reader stretches to its width
/// (`textLength`): its last cluster (`tail`: byte offset and reader's advance) takes the advance
/// a reader gives it at the end of a `<tspan>`, without the font's kerning against the character
/// after it. `unkerned` holds [`reader_advances`] without kerning once a segment needs them.
fn end_segment(
    seg: &mut Segment,
    tail: Option<(usize, f64)>,
    t: &TextObject,
    lay: &vectorcraft_text::TextLayout,
    unkerned: &mut Option<HashMap<usize, (f64, f64)>>,
) {
    let Some((byte, advance)) = tail else { return };
    if seg.scale == 1.0 && t.runs.get(seg.run).is_none_or(|r| !uneven_scale(&r.style)) {
        return;
    }
    if let Some(&(alone, _)) = unkerned.get_or_insert_with(|| reader_advances(t, lay, false)).get(&byte) {
        seg.advance += alone - advance;
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how many times [`reader_advances`] laid out type again on this thread.
    static READER_LAYOUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The advance a reader of live SVG text gives each character cluster of `t` and how far from
/// its pen it draws the cluster's first glyph, keyed by the cluster's byte offset: `t` laid out
/// as point type (which isn't justified) without Mojikumi, whole-point advances or Optical kerning,
/// scaled as `t`'s layout `lay` is by Shrink Text to Fit. Without `kerning`, the font's pair kerning
/// is left out (as manual kerning leaves it out). When that leaves `t` as it is, its glyphs are read from `lay`, which
/// is `t`'s layout, instead of laying it out again.
fn reader_advances(t: &TextObject, lay: &vectorcraft_text::TextLayout, kerning: bool) -> HashMap<usize, (f64, f64)> {
    // Mojikumi that spaces none of the characters sets them as Mojikumi None does.
    let mojikumi = lay.mojikumi_applies(&t.plain_text());
    let mut set = TextObject { kind: TextKind::Point, ..t.clone() };
    for p in std::iter::once(&mut set.para).chain(set.paras.iter_mut()) {
        if mojikumi {
            p.mojikumi = vectorcraft_doc::Mojikumi::None;
            p.mojikumi_before_roman = None;
            p.mojikumi_after_roman = None;
        }
        // A reader spaces words and letters as the font does.
        p.justification = vectorcraft_doc::JustificationOptions::default();
    }
    // It advances by the font's own widths and kerns the pairs the font does.
    if set.whole_widths().is_some() {
        set.set_whole_widths(false, true);
    }
    let turned = !lay.vertical && set.runs.iter().any(|r| r.style.rotation != 0.0);
    for r in &mut set.runs {
        r.style.optical_kerning = false;
        if !kerning {
            r.style.kerning.get_or_insert(0.0);
        }
        // A reader puts no space before a line's first character (`kerningBefore`), no Insert
        // Aki and no Tsume: the segment starts that much further along instead.
        r.style.kerning_before = 0.0;
        r.style.aki_left = 0.0;
        r.style.aki_right = 0.0;
        r.style.tsume = 0.0;
    }
    // The Aki, Tsume and Optical kerning taken off are part of what the source spacing is kept for:
    // the letters `t` sets apart stay apart without them, and spacing that `t` no longer uses does not come back.
    if set.source_spacing.is_some() && set.runs != t.runs {
        let separate = t.source_spacing_in_use().is_some_and(|spacing| spacing.separate);
        set.keep_source_spacing(None, separate);
    }
    let relaid;
    let glyphs = if !turned && set == *t {
        &lay.glyphs
    } else {
        #[cfg(test)]
        READER_LAYOUTS.with(|n| n.set(n.get() + 1));
        let options = vectorcraft_text::LayoutOptions {
            features: vectorcraft_text::OtFeatures { pen_rotation: true, ..Default::default() },
            ..Default::default()
        };
        relaid = vectorcraft_text::layout_with(FontDb::global(), &set, &options);
        &relaid.glyphs
    };
    let mut out: HashMap<usize, (f64, f64)> = HashMap::new();
    let mut lengths: HashMap<usize, usize> = HashMap::new();
    for g in glyphs.iter().filter(|g| g.len > 0) {
        let (advance, _) = out.entry(g.byte).or_insert((0.0, (g.xf.translation().x - g.origin.x) * lay.fit_scale));
        *advance += g.advance * lay.fit_scale;
        lengths.insert(g.byte, g.len);
    }
    // Characters that only one of the two layouts joins (the letters of a ligature in type whose spacing
    // sets them apart): each cluster `t` draws has the advance of its own glyphs.
    let mut own: HashMap<usize, (f64, f64)> = HashMap::new();
    for g in lay.glyphs.iter().filter(|g| g.len > 0 && lengths.get(&g.byte) != Some(&g.len)) {
        let spacing = t.runs.get(g.run).map_or(0.0, |r| letter_spacing(&r.style, lay));
        let (advance, _) = own.entry(g.byte).or_insert((spacing, 0.0));
        *advance += if g.scale > 0.0 { g.width / g.scale } else { g.width };
    }
    out.extend(own);
    out
}

/// The tracking and manual kerning that a reader adds after each character of a run in style `st` of
/// type laid out as `lay`, in text space.
fn letter_spacing(st: &CharStyle, lay: &vectorcraft_text::TextLayout) -> f64 {
    let spacing = (st.tracking + st.kerning.unwrap_or(0.0)) / 1000.0 * st.size * lay.fit_scale * vectorcraft_text::spacing_scale(st, false);
    if spacing.is_finite() { spacing } else { 0.0 }
}

/// One line of bidirectional type, written as one text chunk.
struct BidiLine {
    /// The line's runs in logical order.
    segs: Vec<Segment>,
    /// The point the line is anchored at (text space; the baseline).
    at: (f64, f64),
    /// Its `text-anchor`.
    anchor: &'static str,
}

/// A line of bidirectional type as the layout sets it, in logical order.
struct BidiSource {
    /// Each character a reader draws: its byte offset, its run and what it is drawn as.
    chars: Vec<(usize, usize, String)>,
    /// Each cluster that takes room: its byte offset, its left edge, its advance and whether it is
    /// drawn right to left.
    clusters: Vec<(usize, f64, f64, bool)>,
    /// What each run's underline and strikethrough are drawn by ([`runs_lines_by`]).
    drawn_by: BTreeMap<usize, Option<LinesBy>>,
    /// The baseline.
    y: f64,
    /// The side it is anchored at: its paragraph's alignment ([`line_justify`]), or the right for a
    /// right-to-left line that ends in spaces.
    justify: Justify,
}

/// Type `t` without the Character Direction of each run that only Standard composers set: it has no
/// effect on the layout, and a reader would follow it. `None` when there is nothing to leave out. The
/// runs hold the same characters, so a layout of `t` is one of the copy too.
fn without_unused_directions(t: &TextObject) -> Option<TextObject> {
    if t.runs.iter().all(|r| r.style.char_direction.is_none()) {
        return None;
    }
    let standard = |i: usize| !t.para_at(i).composer.shapes_complex_scripts();
    let mut undirected = t.clone();
    let mut changed = false;
    let mut first = 0;
    for r in &mut undirected.runs {
        // A break belongs to the paragraph it ends.
        let breaks = r.text.matches('\n').count();
        let last = first + breaks - usize::from(r.text.ends_with('\n'));
        if r.style.char_direction.is_some() && (first..=last).all(standard) {
            r.style.char_direction = None;
            changed = true;
        }
        first += breaks;
    }
    changed.then_some(undirected)
}

/// Whether a paragraph of `t` with a Standard composer holds a right-to-left letter. The composer sets it
/// without the joining and the marks a reader gives it, also where a left-to-right override keeps the
/// letters in typed order.
fn standard_rtl_letter(t: &TextObject) -> bool {
    vectorcraft_text::typed_order_can_change(t)
        && t.plain_text()
            .split('\n')
            .enumerate()
            .any(|(i, paragraph)| !t.para_at(i).composer.shapes_complex_scripts() && vectorcraft_text::has_rtl_letter(paragraph))
}

/// Whether a reader sets characters of `lines` right to left in a left-to-right `<text>`.
/// Paragraph separators that survive XML filtering are read as spaces. Some readers resolve the
/// whole `<text>` as one paragraph and others each line on its own.
fn reader_reorders(lines: &[String]) -> bool {
    use unicode_bidi::{BidiClass, bidi_class};
    use vectorcraft_text::reader_sets_rtl;
    let lines: Vec<String> = lines
        .iter()
        .map(|line| line.chars().filter_map(xml_text_char).map(|c| if bidi_class(c) == BidiClass::B { ' ' } else { c }).collect())
        .collect();
    reader_sets_rtl(&lines.concat()) || lines.iter().any(|line| reader_sets_rtl(line))
}

/// The lines of bidirectional type `t`, laid out as `lay`, for a `<text>` whose base direction is
/// right to left (true) or left to right. `None` for type on a path, and when a reader would draw a
/// line differently: in type that is justified, spaced, optically kerned or scaled in ways SVG text
/// has no form for on such a line, that places something inside it (a tab, an inline graphic, a list
/// marker), or that a reader's bidi algorithm would put in another order.
fn bidi_lines(t: &TextObject, lay: &vectorcraft_text::TextLayout) -> Option<(bool, Vec<BidiLine>)> {
    // On a path each character has its own place and angle, and whole-point advances are the layout's.
    if matches!(t.kind, TextKind::OnPath { .. }) || !t.fractional_widths || t.system_layout {
        return None;
    }
    let plain = t.plain_text();
    if lay.vertical || !lay.markers.is_empty() || !lay.repeat_marks.is_empty() || plain.contains('\t') || lay.mojikumi_applies(&plain) {
        return None;
    }
    let placed = |r: &vectorcraft_doc::TextRun| {
        let st = &r.style;
        r.inline.is_some()
            || st.optical_kerning
            || uneven_scale(st)
            || [st.rotation, st.kerning_before, st.aki_left, st.aki_right, st.tsume].iter().any(|v| *v != 0.0)
    };
    // A Standard composer sets its lines in typed order, and complex scripts without the joining and
    // marks a reader gives them.
    let composed = |p: &vectorcraft_doc::ParaStyle| {
        matches!(p.justify, Justify::Auto | Justify::Left | Justify::Center | Justify::Right)
            && p.composer.shapes_complex_scripts()
            && t.layout_justification(p).desired_is_default()
    };
    if t.runs.iter().any(|r| !r.text.is_empty() && placed(r)) || !(0..t.paragraph_count()).all(|i| composed(t.para_at(i))) {
        return None;
    }
    // Readers differ in the side of a right-to-left character its letter spacing goes to.
    let tracked = |st: &CharStyle| st.tracking != 0.0 || st.kerning.is_some_and(|k| k != 0.0);
    let spaced = |g: &vectorcraft_text::PositionedGlyph| g.rtl && t.runs.get(g.run).is_some_and(|r| tracked(&r.style));
    if lay.glyphs.iter().any(spaced) {
        return None;
    }
    let mut starts = Vec::with_capacity(t.runs.len());
    let mut end = 0;
    for r in &t.runs {
        starts.push(end);
        end += r.text.len();
    }
    let mut lines = Vec::with_capacity(lay.lines.len());
    for line in &lay.lines {
        let source = bidi_source(t, lay, &plain, &starts, line)?;
        if !source.chars.is_empty() {
            lines.push(source);
        }
    }
    if lines.is_empty() {
        return None;
    }
    // Some readers resolve the whole <text> as one paragraph and others each line on its own: both
    // have to draw every line as the layout does.
    let drawn =
        |rtl: bool| reader_draws(t, &lines, rtl) && (lines.len() == 1 || lines.iter().all(|line| reader_draws(t, std::slice::from_ref(line), rtl)));
    let rtl = [true, false].into_iter().filter(|&rtl| !rtl || lay.lines.iter().any(|l| l.rtl)).find(|&rtl| drawn(rtl))?;
    Some((rtl, lines.into_iter().map(|line| bidi_line(t, line, rtl)).collect()))
}

/// Line `line` of the layout `lay` of `t`, whose text is `plain` and whose runs start at the bytes
/// `starts`. `None` when its glyphs don't share a baseline, or one stands for no character of the
/// text (a hyphen the layout adds) or takes room for a character SVG text can't hold, or when the
/// line wraps or changes its run between two letters that may join ([`splits_joined_word`]).
fn bidi_source(
    t: &TextObject,
    lay: &vectorcraft_text::TextLayout,
    plain: &str,
    starts: &[usize],
    line: &vectorcraft_text::LineInfo,
) -> Option<BidiSource> {
    if splits_joined_word(plain, line, starts) {
        return None;
    }
    let text = written_text(plain, line)?;
    let end = line.start + text.len();
    let mut chars: Vec<(usize, usize, String)> = Vec::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        let byte = line.start + i;
        // The last run that starts at or before the character holds it: empty runs start earlier.
        let run = starts.partition_point(|&s| s <= byte).checked_sub(1)?;
        let mut shown = shown_text(c.encode_utf8(&mut [0; 4]), &t.runs.get(run)?.style);
        shown.retain(craft_xml::is_xml_char);
        if !shown.is_empty() {
            chars.push((byte, run, shown));
        }
    }
    let mut y = None;
    let mut clusters: BTreeMap<usize, (f64, f64, bool)> = BTreeMap::new();
    for g in lay.glyphs.get(line.glyph_start..line.glyph_end)? {
        if g.len == 0 {
            return None;
        }
        if g.byte >= end {
            continue;
        }
        if (g.origin.y - *y.get_or_insert(g.origin.y)).abs() > PLACE_TOLERANCE {
            return None;
        }
        let (left, advance, _) = clusters.entry(g.byte).or_insert((g.origin.x, 0.0, g.rtl));
        *left = left.min(g.origin.x);
        *advance += g.advance;
    }
    let clusters: Vec<_> =
        clusters.into_iter().filter(|(_, (_, advance, _))| *advance != 0.0).map(|(byte, (left, advance, rtl))| (byte, left, advance, rtl)).collect();
    if clusters.iter().any(|c| chars.binary_search_by_key(&c.0, |ch| ch.0).is_err()) {
        return None;
    }
    let para = plain.as_bytes().get(..line.start).map_or(0, |b| b.iter().filter(|&&c| c == b'\n').count());
    // The layout aligns a right-to-left line without the spaces typed at its end, which it draws left
    // of the line, and a reader anchors the line with them. Only the line's right end is the same.
    let hangs = line.rtl && text.ends_with(char::is_whitespace);
    let justify = if hangs { Justify::Right } else { line_justify(t.para_at(para).justify, line) };
    Some(BidiSource { chars, clusters, drawn_by: runs_lines_by(lay, line), y: y.unwrap_or(line.baseline), justify })
}

/// For each run on line `line` of `lay`, what its underline and strikethrough are drawn by
/// ([`lines_by`]). `None` for a run that other characters part, when the canvas draws the lines of its
/// parts by glyphs of different fonts or heights: the run is one `<tspan>`, which gives one line.
fn runs_lines_by(lay: &vectorcraft_text::TextLayout, line: &vectorcraft_text::LineInfo) -> BTreeMap<usize, Option<LinesBy>> {
    let mut out: BTreeMap<usize, Option<LinesBy>> = BTreeMap::new();
    let glyphs = lay.glyphs.get(line.glyph_start..line.glyph_end).unwrap_or_default();
    for (g, by) in glyphs.iter().zip(lines_by(lay, line)) {
        let known = out.entry(g.run).or_insert(Some(by));
        if known.is_some_and(|(font, height)| font != by.0 || (height - by.1).abs() > PLACE_TOLERANCE) {
            *known = None;
        }
    }
    out
}

/// Whether a reader that takes `lines` of `t` as one paragraph with the base direction `rtl` draws
/// each cluster where the layout does: the clusters of each line one after the other from its left
/// edge, in the order the bidi algorithm gives them (UAX #9 L1-L2), each in its own direction and
/// with no other line's between them.
fn reader_draws(t: &TextObject, lines: &[BidiSource], rtl: bool) -> bool {
    use unicode_bidi::{BidiInfo, Level};
    // The text as a reader sees it, a run's `unicode-bidi="embed"` as the embedding controls it
    // stands for, and where each character is in it.
    let mut text = String::new();
    let mut at: HashMap<usize, usize> = HashMap::new();
    for run in lines.iter().flat_map(|line| line.chars.chunk_by(|a, b| a.1 == b.1)) {
        let direction = run.first().and_then(|c| t.runs.get(c.1)).and_then(|r| r.style.char_direction);
        match direction {
            Some(vectorcraft_doc::ParaDirection::RightToLeft) => text.push('\u{202B}'),
            Some(vectorcraft_doc::ParaDirection::LeftToRight) => text.push('\u{202A}'),
            None => {}
        }
        for (byte, _, shown) in run {
            at.insert(*byte, text.len());
            text.push_str(shown);
        }
        if direction.is_some() {
            text.push('\u{202C}');
        }
    }
    let info = BidiInfo::new(&text, Some(if rtl { Level::rtl() } else { Level::ltr() }));
    let [para] = info.paragraphs.as_slice() else { return false };
    let levels = info.reordered_levels(para, para.range.clone());
    let clusters: Vec<_> = lines.iter().enumerate().flat_map(|(line, source)| source.clusters.iter().map(move |c| (line, c))).collect();
    let level = |c: &(usize, &(usize, f64, f64, bool))| levels.get(*at.get(&c.1.0)?).copied();
    let Some(levels) = clusters.iter().map(level).collect::<Option<Vec<Level>>>() else { return false };
    // Where each line's next cluster goes, once the line has started.
    let mut pens: Vec<Option<f64>> = vec![None; lines.len()];
    let mut last = None;
    BidiInfo::reorder_visual(&levels).into_iter().all(|i| {
        let (Some(&(line, &(_, left, advance, rtl))), Some(level)) = (clusters.get(i), levels.get(i)) else { return false };
        let Some(pen) = pens.get_mut(line) else { return false };
        let from = match (*pen, last == Some(line)) {
            (Some(pen), true) => pen,
            // The line's first cluster is its leftmost.
            (None, _) => lines.get(line).into_iter().flat_map(|l| &l.clusters).map(|c| c.1).fold(left, f64::min),
            // Characters of another line lie between this line's: a reader leaves their room empty.
            (Some(_), false) => return false,
        };
        *pen = Some(from + advance);
        last = Some(line);
        (left - from).abs() <= PLACE_TOLERANCE && rtl == level.is_rtl()
    })
}

/// Line `line` of `t` as the text chunk to write in a `<text>` whose base direction is `rtl`. SVG
/// anchors a chunk at its start or end in the direction of its first character's element, which is
/// at the right of right-to-left text (https://www.w3.org/TR/SVG2/text.html#TextAnchorProperty).
fn bidi_line(t: &TextObject, line: BidiSource, rtl: bool) -> BidiLine {
    let left = line.clusters.iter().map(|c| c.1).reduce(f64::min).unwrap_or(0.0);
    let width: f64 = line.clusters.iter().map(|c| c.2).sum();
    let first_rtl = line
        .chars
        .first()
        .and_then(|c| t.runs.get(c.1))
        .and_then(|r| r.style.char_direction)
        .map_or(rtl, |d| d == vectorcraft_doc::ParaDirection::RightToLeft);
    let (x, anchor) = match line.justify {
        Justify::Center => (left + width / 2.0, "middle"),
        Justify::Right => (left + width, if first_rtl { "start" } else { "end" }),
        _ => (left, if first_rtl { "end" } else { "start" }),
    };
    let segs = line
        .chars
        .chunk_by(|a, b| a.1 == b.1)
        .filter_map(|chars| {
            let run = chars.first()?.1;
            Some((run, capital_pieces(chars.iter().map(|c| c.2.clone()), &t.runs.get(run)?.style)))
        })
        .flat_map(|(run, pieces)| pieces.into_iter().map(move |piece| (run, piece)))
        .map(|(run, (text, unspaced))| {
            let lines = line.drawn_by.get(&run).copied().flatten();
            let (brk, turn_dy, scale, repeat_widen, marker) = (false, None, 1.0, 0.0, false);
            Segment { run, x, y: line.y, text, advance: 0.0, brk, turn_dy, scale, repeat_widen, marker, lines, unspaced, capitals: vec![] }
        })
        .collect();
    BidiLine { segs, at: (x, line.y), anchor }
}

/// Whether the fonts embedded for bidirectional type `t`, laid out as `lay`, draw its characters as
/// the layout does. A subset holds each character's own glyph and none of the font's layout features
/// ([`FontFace::embed`]), so it has no joined, mirrored or combined forms, no ligatures or kerning
/// and no marks placed on their letters. A line is one text chunk: a left-to-right word drawn wider
/// or narrower would move the right-to-left characters beside it too, and the runs after its own. A
/// left-to-right line of one run has neither: it is drawn as in left-to-right type, which is live with
/// a subset whether the font kerns it or not.
fn embedded_fonts_draw_bidi(t: &TextObject, lay: &vectorcraft_text::TextLayout) -> bool {
    embedded_fonts_draw_lines(t, lay, |line| line.iter().all(|g| !g.rtl) && line.windows(2).all(|w| matches!(w, [a, b] if a.run == b.run)))
}

/// Whether the embedded fonts draw every character of type `t` as its layout `lay` does, as
/// [`embedded_fonts_draw_bidi`] asks of all but its plain lines.
fn embedded_fonts_draw(t: &TextObject, lay: &vectorcraft_text::TextLayout) -> bool {
    !lay.lines.is_empty() && embedded_fonts_draw_lines(t, lay, |_| false)
}

/// [`embedded_fonts_draw_bidi`], with the lines that `spared` picks out taken to be drawn alike.
fn embedded_fonts_draw_lines(
    t: &TextObject,
    lay: &vectorcraft_text::TextLayout,
    spared: impl Fn(&[&vectorcraft_text::PositionedGlyph]) -> bool,
) -> bool {
    use vectorcraft_text::embed::Embedding;
    let db = FontDb::global();
    let plain = t.plain_text();
    // The face of the glyph before, and whether it is embedded without its layout features. One that
    // may be subset counts as without them, also where it is embedded whole for its layout features.
    let mut last: Option<(Arc<FontFace>, bool)> = None;
    let mut draws = |line: &[&vectorcraft_text::PositionedGlyph], i: usize, g: &vectorcraft_text::PositionedGlyph| {
        // Color glyphs are not embedded, and a character without ink or room (a direction mark, a
        // soft return, a soft hyphen) looks the same in any font.
        if g.image.is_some() || g.colour.is_some() || (g.outline.elements().is_empty() && g.advance.abs() <= PLACE_TOLERANCE) {
            return true;
        }
        if last.as_ref().is_none_or(|(face, _)| face.id() != g.font_id) {
            last = db.face_by_id(g.font_id).map(|face| {
                let bare = match face.embedding() {
                    Embedding::Subset => true,
                    Embedding::Whole => !face.variations().is_empty(),
                    Embedding::Forbidden => false,
                };
                (face, bare)
            });
        }
        let Some((face, _)) = last.as_ref().filter(|(_, bare)| *bare) else { return true };
        let Some(st) = t.runs.get(g.run).map(|r| &r.style) else { return false };
        let shown = shown_text(plain.get(g.byte..g.byte + g.len).unwrap_or(""), st);
        // A character shown as several (`ß` in All Caps) has a glyph for each of them, in order.
        let before = line.iter().take(i).rev().take_while(|o| o.byte == g.byte).count();
        let after = line.iter().skip(i + 1).take_while(|o| o.byte == g.byte).count();
        let count = shown.chars().count();
        let Some(c) = shown.chars().nth(before).filter(|_| before + 1 + after == count) else { return false };
        // The tracking and manual kerning written as `letter-spacing`, which a reader adds after
        // each character, and the layout once after all that one character is shown as.
        let spacing = (st.tracking + st.kerning.unwrap_or(0.0)) / 1000.0 * st.size * lay.fit_scale * vectorcraft_text::spacing_scale(st, false);
        if count > 1 && (g.rtl || spacing != 0.0) {
            return false;
        }
        // The font's kerning is in the advance after the glyph's own width, or moves the glyph along
        // it. A mark moved up or down alone is drawn off its pen position ([`PositionedGlyph::pivot`]).
        let unkerned = (g.advance - g.width - spacing).abs() <= PLACE_TOLERANCE && g.width_start.abs() <= PLACE_TOLERANCE;
        let at_pen = (g.xf * g.pivot - g.xf.translation().to_point()).hypot() <= PLACE_TOLERANCE;
        // A subset leaves out a character the font has no glyph for, and a viewer draws it in another font.
        unkerned && at_pen && g.gid != 0 && face.glyph_for(c) == g.gid
    };
    lay.lines.iter().all(|line| {
        let end = line.start + written_text(&plain, line).unwrap_or("").len();
        let glyphs = lay.glyphs.get(line.glyph_start..line.glyph_end).unwrap_or_default();
        let written: Vec<_> = glyphs.iter().filter(|g| g.byte < end).collect();
        spared(&written) || written.iter().enumerate().all(|(i, g)| draws(&written, i, g))
    })
}

/// Whether line `line` of a layout of `plain`, whose runs start at the bytes `starts`, wraps or goes
/// from one run to the next between two letters that may join ([`inside_joined_word`]). The layout
/// keeps their joined forms, and some readers draw the final and initial forms on the two sides of a
/// line end or of a `<tspan>`.
fn splits_joined_word(plain: &str, line: &vectorcraft_text::LineInfo, starts: &[usize]) -> bool {
    let runs = starts.iter().copied().filter(|&at| line.start < at && at < line.end).map(|at| (at, line.end));
    runs.chain([(line.end, plain.len())]).any(|(at, end)| match (plain.get(line.start..at), plain.get(at..end)) {
        (Some(before), Some(after)) => inside_joined_word(before, after),
        _ => false,
    })
}

/// Whether two letters of a right-to-left script whose letters may join, any but Hebrew, stand on
/// both sides of the place between `before` and `after`.
fn inside_joined_word(before: &str, after: &str) -> bool {
    use unicode_bidi::{BidiClass, bidi_class};
    let joins = |c: char| {
        c.is_alphabetic() && matches!(bidi_class(c), BidiClass::R | BidiClass::AL) && !matches!(c, '\u{590}'..='\u{5FF}' | '\u{FB1D}'..='\u{FB4F}')
    };
    // Joining goes on across marks and invisible format characters, and stops at a zero width non-joiner.
    let skipped =
        |c: &char| *c != '\u{200C}' && (matches!(bidi_class(*c), BidiClass::NSM | BidiClass::BN) || matches!(c, '\u{200E}' | '\u{200F}' | '\u{61C}'));
    before.chars().rev().find(|c| !skipped(c)).is_some_and(joins) && after.chars().find(|c| !skipped(c)).is_some_and(joins)
}

/// The text of line `line` of a layout of `plain` that is written: without the spaces where the
/// line wrapped (it doesn't end its paragraph), which don't belong to it.
fn written_text<'a>(plain: &'a str, line: &vectorcraft_text::LineInfo) -> Option<&'a str> {
    let text = plain.get(line.start..line.end)?;
    let wrapped = plain.get(line.end..).is_some_and(|rest| !rest.is_empty() && !rest.starts_with('\n'));
    Some(if wrapped { text.trim_end() } else { text })
}

/// Where a line of segments starts: where its first segment starts or, `anchor`ed (0.5: center, 1:
/// right end), that point of its width. `None` for an empty line.
fn line_start(line: &[Segment], anchor: Option<f64>) -> Option<(f64, f64)> {
    let (first, last) = (line.first()?, line.last()?);
    let x = match anchor {
        Some(f) => first.x + f * (last.x + last.advance - first.x),
        None => first.x,
    };
    Some((x, first.y))
}

#[cfg(test)]
mod tests;
