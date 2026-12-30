use super::*;

/// Escape a double-quoted attribute, retaining VectorCraft's apostrophe entity spelling.
pub(super) fn xml_attr_escape(s: &str) -> String {
    let escaped = craft_xml::esc_attr(s);
    if escaped.contains('\'') { escaped.replace('\'', "&apos;") } else { escaped }
}

/// Escape type for XML content. Characters XML 1.0 does not allow are dropped, except the line
/// and page breaks (U+000B, U+000C) other apps paste, which become spaces.
pub(super) fn xml_text(s: &str) -> String {
    let s: String = s
        .chars()
        .filter_map(|c| match c {
            '\u{b}' | '\u{c}' => Some(' '),
            c if craft_xml::is_xml_char(c) => Some(c),
            _ => None,
        })
        .collect();
    xml_escape(&s)
}

pub(super) fn valid_xml_value(s: &str) -> bool {
    s.chars().all(craft_xml::is_xml_char)
}

/// An XML name without a colon (an NCName): a letter or `_`, then [`xml_name_char`]s.
pub(super) fn xml_ncname(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_') && chars.all(xml_name_char)
}

/// Namespace-free XML 1.0 NameChar. The fixed `data-` prefix supplies NameStartChar.
fn xml_name_char(c: char) -> bool {
    matches!(c,
        'A'..='Z' | 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '\u{b7}' |
        '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{2ff}' |
        '\u{300}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' | '\u{200c}'..='\u{200d}' |
        '\u{203f}'..='\u{2040}' | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}' |
        '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' |
        '\u{10000}'..='\u{effff}'
    )
}

/// Write every character of `s` beyond ISO 8859-1 as a character reference. Called only when
/// names fit Latin-1, so references occur in values, text or style sheets.
pub(super) fn latin1_refs(s: &mut String) {
    if s.chars().all(|c| u32::from(c) < 0x100) {
        return;
    }
    let mut o = String::with_capacity(s.len() + 64);
    for c in s.chars() {
        if u32::from(c) < 0x100 {
            o.push(c);
        } else {
            let _ = write!(o, "&#x{:X};", u32::from(c));
        }
    }
    *s = o;
}

/// A CSS declaration block as the literal value of an `<!ENTITY>`: quotes, `%` and markup
/// characters become references that still read as themselves inside the `style` attribute.
pub(super) fn entity_value(decl: &str) -> String {
    let mut o = String::with_capacity(decl.len());
    for c in decl.chars() {
        match c {
            '"' => o.push_str("&#34;"),
            '%' => o.push_str("&#37;"),
            // Doubly escaped: the entity's replacement text is parsed again where it is used.
            '&' => o.push_str("&#38;#38;"),
            '<' => o.push_str("&#38;#60;"),
            _ => o.push(c),
        }
    }
    o
}

/// The Dublin Core terms File Info writes to `<metadata>`: the format, title, author (creator),
/// description, each keyword (subject), copyright notice and URL (rights) and created date, the
/// empty ones left out.
fn dublin_core(doc: &Document) -> Vec<(&'static str, String)> {
    let info = &doc.metadata;
    let mut terms = vec![("format", "image/svg+xml".to_string())];
    let created = info.created.map(vectorcraft_doc::metadata::iso8601).unwrap_or_default();
    let fields = [("title", doc.info_title()), ("creator", info.author.as_str()), ("description", info.description.as_str())];
    let rights = [("rights", info.copyright_notice.as_str()), ("rights", info.copyright_url.as_str()), ("date", created.as_str())];
    let keywords = info.keywords.iter().map(|k| ("subject", k.as_str()));
    terms.extend(fields.into_iter().chain(keywords).chain(rights).filter(|(_, v)| !v.trim().is_empty()).map(|(k, v)| (k, v.to_string())));
    terms
}

/// Turn an object name into a valid, readable XML id.
pub(crate) fn sanitize_id(name: &str) -> String {
    let mut s: String = name.trim().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).collect();
    if s.is_empty() || !s.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        s.insert(0, '_');
    }
    s
}

/// The name that supplies an object's SVG ID. An explicit clear hides the ID in the source
/// editor, while a normal export can still use the Layers name.
pub(crate) fn object_id_name(node: &Node, editor_markers: bool) -> Option<&str> {
    let custom = node.extras().attrs.as_deref().and_then(|attrs| attrs.svg_id.as_deref());
    if editor_markers && custom == Some("") {
        return None;
    }
    custom.filter(|id| !id.is_empty()).or(node.name.as_deref()).filter(|name| !name.is_empty())
}

impl Writer<'_> {
    /// Writing the SVG Tiny 1.2 profile?
    pub(super) fn tiny(&self) -> bool {
        self.opts.profile == Profile::Tiny12
    }

    /// The id of a new `<clipPath>`. The SVG Tiny 1.2 profile keeps clipping paths, with a warning.
    pub(super) fn clip_path_id(&mut self) -> String {
        if self.tiny() {
            self.warn("SVG Tiny 1.2 has no clipping paths: viewers limited to it draw clipped art whole");
        }
        self.fresh_id("clip-path")
    }

    /// Writes the `<clipPath>` of the clipping path `clip`: its id, and whether it has a region to clip to.
    /// The region is the one every output clips to. With nothing to clip by, an empty clip path hides the
    /// clipped art.
    pub(super) fn clip_path_def(&mut self, clip: &Arc<Node>) -> (String, bool) {
        let cid = self.clip_path_id();
        self.def(1, &format!("<clipPath id=\"{cid}\">"));
        let region = vectorcraft_effects::clip_outline_for_output(clip);
        if matches!(clip.kind, NodeKind::Group { .. }) {
            self.clip_regions.note(clip, region.is_some());
        }
        if let Some((bp, rule)) = &region {
            let d = self.path_d(&PathData::from_bezpath(bp), self.xf);
            let r = if *rule == FillRule::EvenOdd { " clip-rule=\"evenodd\"" } else { "" };
            self.def(2, &format!("<path d=\"{d}\"{r}/>"));
        }
        self.def(1, "</clipPath>");
        (cid, region.is_some())
    }

    pub(super) fn num(&self, v: f64) -> String {
        fmt_num(v, self.decimals)
    }

    pub(super) fn indent(&self, depth: usize) -> String {
        if self.opts.minify { String::new() } else { "  ".repeat(depth) }
    }

    pub(super) fn line(&mut self, s: &str) {
        let ind = self.indent(self.depth);
        self.body.push_str(&ind);
        self.body.push_str(&merge_class_attrs(s));
        if !self.opts.minify {
            self.body.push('\n');
        }
    }

    pub(super) fn def(&mut self, depth: usize, s: &str) {
        let ind = self.indent(depth + 1);
        self.defs.push_str(&ind);
        self.defs.push_str(s);
        if !self.opts.minify {
            self.defs.push('\n');
        }
    }

    pub(super) fn fresh_id(&mut self, prefix: &str) -> String {
        let next = self.next_fresh.entry(prefix.to_owned()).or_insert(1);
        loop {
            let id = format!("{}{prefix}-{next}", self.id_prefix);
            *next += 1;
            if self.used_ids.insert(id.clone()) {
                return id;
            }
        }
    }

    /// `base` (with the unique prefix) if free, else `base-2`, `base-3`…
    pub(super) fn unique_id(&mut self, base: &str) -> String {
        let base = format!("{}{base}", self.id_prefix);
        if self.used_ids.insert(base.clone()) {
            return base;
        }
        let next = self.next_suffix.entry(base.clone()).or_insert(2);
        loop {
            let cand = format!("{base}-{next}");
            *next += 1;
            if self.used_ids.insert(cand.clone()) {
                return cand;
            }
        }
    }

    /// Reserve ids for every named object up front so generated def ids never collide with them.
    /// Symbols' art takes no ids, also where the drawing holds it placed by an instance (every
    /// instance of the symbol writes it).
    pub(super) fn assign_name_ids(&mut self) {
        if self.opts.object_ids == ObjectIds::Minimal {
            return;
        }
        let mut art = HashSet::new();
        for s in &self.doc.symbols {
            s.art.walk(&mut |n| {
                art.insert(n.id);
            });
        }
        // Unpainted clip geometry is emitted only inside an anonymous clip definition.
        // Its name must not reserve the identity of the visible art split from it.
        // Track the node itself: combined documents can reuse a numeric id for a layer.
        let mut unpainted_clips = HashSet::new();
        self.doc.walk(|n| {
            if let Some(clip) = n.clipping_path().filter(|clip| clip.name.is_some())
                && !self.clip_regions.paints(clip, self.opts.hidden_layers)
            {
                unpainted_clips.insert(std::ptr::from_ref(clip.as_ref()));
            }
        });
        let mut named: Vec<(NodeId, String)> = Vec::new();
        self.doc.walk(|n| {
            // Ruler guides are not written, so their names reserve no id.
            if n.is_ruler_guide() || art.contains(&n.id) || unpainted_clips.contains(&std::ptr::from_ref(n)) {
                return;
            }
            if let Some(name) = object_id_name(n, self.opts.editor_markers) {
                named.push((n.id, sanitize_id(name)));
            }
        });
        // Reserve names from the last source ID edit before allocating new or renamed objects.
        for (node, base) in &named {
            if let Some(retained) = self.doc.svg_source_id(*node, base).map(sanitize_id) {
                let id = self.unique_id(&retained);
                self.names.insert(*node, id);
            }
        }
        for (id, base) in named {
            if self.names.contains_key(&id) {
                continue;
            }
            let cand = self.unique_id(&base);
            self.names.insert(id, cand);
        }
    }

    /// Number the layers of the saved guides that the file gives no name to find them by: unnamed
    /// ones, ones whose name XML can't hold or another layer has too, and all with Minimal object ids.
    /// Called after the named objects' ids are taken.
    pub(super) fn assign_guide_marks(&mut self) {
        let guides = self.saved_guides();
        if guides.is_empty() {
            return;
        }
        // How many layers have each name.
        let mut names: HashMap<String, usize> = HashMap::new();
        self.doc.walk(|n| {
            if let Some(name) = n.name.as_ref().filter(|_| n.is_layer()) {
                *names.entry(name.clone()).or_default() += 1;
            }
        });
        let is_unique = |name: &str| valid_xml_value(name) && names.get(name) == Some(&1);
        let mut marks = HashMap::new();
        for layer in guides.into_iter().filter_map(|g| g.layer) {
            if marks.contains_key(&layer) {
                continue;
            }
            let is_named = self.names.contains_key(&layer) && self.doc.node(layer).and_then(|n| n.name.as_deref()).is_some_and(is_unique);
            if !is_named {
                marks.insert(layer, marks.len() + 1);
            }
        }
        self.guide_marks = marks;
    }

    /// Whether the element of `n` goes without the object's identity: this is a copy of the object, or
    /// another element has it.
    pub(super) fn identity_hidden(&self, n: &Node) -> bool {
        self.anonymous || self.suppress_identity || self.identified_elsewhere.contains(&n.id)
    }

    /// ` id="…"` for a named object, plus ` data-name="…"` with the name itself when the id had to
    /// differ from it (spaces, punctuation, duplicates, the unique prefix).
    /// The id of `n`'s element (with its name when the id isn't it), then the object's own data
    /// as `data-*` attributes. Sublayers, and layers without an id or with opacity, a blend mode, a
    /// mask or raster effects, also have their import marker ([`crate::import::SUBLAYER`]), and those in
    /// [`Writer::guide_marks`] their number. An object written as
    /// several elements, such as the pieces of a bent image, has its id on the first; another one
    /// that has the name itself gets an id of its own from it, and the rest have none. An element
    /// written without the object's identity still says that it blends with the art below
    /// ([`Self::mixes`]).
    pub(super) fn id_attr(&mut self, n: &Node) -> String {
        if self.identity_hidden(n) {
            return self.mixes(n).to_string();
        }
        let mut element_id = self.names.get(&n.id).cloned();
        if element_id.is_some() && !self.identified.insert(n.id) {
            element_id = object_id_name(n, self.opts.editor_markers).map(sanitize_id).map(|base| self.unique_id(&base));
        }
        let mut out = element_id.as_deref().map_or_else(String::new, |id| format!(" id=\"{}\"", xml_escape(id)));
        if self.opts.editor_markers {
            let _ = write!(out, " data-vc-source-node=\"{}\"", n.id.0);
        }
        if let Some(id) = element_id.as_deref().filter(|_| !self.bound.is_empty()) {
            self.note_bound(n.id, id);
        }
        if let (Some(id), Some(name)) = (element_id.as_deref(), n.name.as_deref())
            && name != id
        {
            if valid_xml_value(name) {
                out.push_str(&format!(" data-name=\"{}\"", xml_attr_escape(name)));
            } else {
                self.warn("Object names containing invalid XML characters were left out of SVG name attributes");
            }
        }
        if !self.opts.editor_markers
            && self.opts.object_ids == ObjectIds::LayerNames
            && element_id.is_some()
            && n.extras().attrs.as_deref().and_then(|attrs| attrs.svg_id.as_deref()).is_some_and(|id| !id.is_empty())
        {
            let _ = write!(out, " {}=\"true\"", crate::EXPLICIT_ID);
        }
        // Import reads a top-level `<g>` with an id that only holds or clips its art as a layer also
        // without the mark.
        if n.is_layer() {
            let plain = n.opacity >= 1.0 && n.blend == BlendMode::Normal;
            if self.layer_nest > 1 {
                let _ = write!(out, " {}=\"sublayer\"", crate::import::SUBLAYER);
            } else if (element_id.is_none() || !plain || self.wrapped_layer == Some(n.id)) && !self.opts.editor_markers {
                let _ = write!(out, " {}=\"layer\"", crate::import::SUBLAYER);
            }
            let mark = self.guide_marks.get(&n.id).map(|mark| format!(" {}=\"{mark}\"", crate::import::GUIDE_LAYER));
            out.push_str(&mark.unwrap_or_default());
        }
        out.push_str(self.mixes(n));
        let classes: Vec<&str> = n
            .extras()
            .attrs
            .as_deref()
            .map_or(&[][..], |a| a.classes.as_slice())
            .iter()
            .map(String::as_str)
            .filter(|class| crate::source::valid_class_token(class))
            .collect();
        // SVG Tiny 1.2 has `class` among its core attributes, so every profile writes them.
        if !classes.is_empty() {
            if self.opts.styling == Styling::InternalCss {
                let id_prefix = self.id_prefix;
                self.user_class_prefixes.extend(classes.iter().flat_map(|class| class.split_ascii_whitespace()).filter_map(|class| {
                    let (prefix, number) = class.rsplit_once('-')?;
                    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
                        return None;
                    }
                    let local = prefix.strip_prefix(id_prefix).or_else(|| {
                        let (scope, local) = prefix.strip_prefix('u')?.split_once('-')?;
                        (scope.len() == 10 && scope.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(local)
                    })?;
                    Some(local.to_owned())
                }));
            }
            out.push_str(&format!(" class=\"{}\"", xml_attr_escape(&classes.join(" "))));
        }
        let mut keys = HashSet::new();
        for (k, v) in n.extras().attrs.as_deref().map_or(&[][..], |a| a.data.as_slice()) {
            // Ours (`name`, `vc-…`) are written by the export itself.
            if k == "name" || k.starts_with("vc-") {
                continue;
            }
            if k.is_empty() || !k.chars().all(xml_name_char) || !valid_xml_value(v) {
                self.warn("Data attributes with invalid XML names or characters were left out of SVG");
                continue;
            }
            // Native data is an ordered list. Keep the first valid value of each key.
            if !keys.insert(k.as_str()) {
                self.warn("Repeated data attribute keys were written only once in SVG");
                continue;
            }
            self.non_latin1_names |= k.chars().any(|c| u32::from(c) > 0xff);
            out.push_str(&format!(" data-{k}=\"{}\"", xml_attr_escape(v)));
        }
        self.foreign_attrs(n, &mut out);
        self.event_attrs(n, &mut out);
        out
    }

    /// `n`'s attributes in other applications' namespaces (`plotter:pen="2"`), added to `out`.
    /// Each namespace is declared once, on the root, under the prefix the file gave it unless the
    /// export uses that prefix itself or for another namespace ([`Writer::foreign_prefix`]).
    fn foreign_attrs(&mut self, n: &Node, out: &mut String) {
        let attrs = n.extras().attrs.as_deref().map_or(&[][..], |a| a.foreign.as_slice());
        let mut seen = HashSet::new();
        for a in attrs {
            if !xml_ncname(&a.prefix) || !xml_ncname(&a.name) || a.ns.is_empty() || !valid_xml_value(&a.ns) || !valid_xml_value(&a.value) {
                self.warn("Attributes of other applications with invalid XML names or characters were left out of SVG");
                continue;
            }
            // Native data is a list: one attribute per namespace and name.
            if !seen.insert((a.ns.as_str(), a.name.as_str())) {
                self.warn("Repeated attributes of other applications were written only once in SVG");
                continue;
            }
            let prefix = self.foreign_prefix(&a.ns, &a.prefix);
            self.non_latin1_names |= prefix.chars().chain(a.name.chars()).any(|c| u32::from(c) > 0xff);
            out.push_str(&format!(" {prefix}:{}=\"{}\"", a.name, xml_attr_escape(&a.value)));
        }
    }

    /// The prefix namespace `ns` is written under: `wanted` (the file's), else `wanted2`,
    /// `wanted3`… when the export's own prefixes or another namespace already have it. XML keeps
    /// prefixes starting with `xml` for itself: those become `ns`, `ns2`…
    fn foreign_prefix(&mut self, ns: &str, wanted: &str) -> String {
        if let Some(p) = self.foreign_ns.get(ns) {
            return p.clone();
        }
        const OURS: [&str; 5] = ["svg", "xlink", "rdf", "dc", "vectorcraft"];
        let base = if wanted.to_ascii_lowercase().starts_with("xml") { "ns" } else { wanted };
        let taken = |p: &str| OURS.contains(&p) || self.foreign_ns.values().any(|q| q == p);
        let mut prefix = base.to_string();
        let mut k = 2;
        while taken(&prefix) {
            prefix = format!("{base}{k}");
            k += 1;
        }
        self.foreign_ns.insert(ns.to_string(), prefix.clone());
        prefix
    }

    /// Window › SVG Interactivity: `n`'s events as event attributes (`onclick="…"`), added to
    /// `out`. The SVG Tiny 1.2 profile leaves them out with a warning.
    fn event_attrs(&mut self, n: &Node, out: &mut String) {
        let events = n.extras().attrs.as_deref().map_or(&[][..], |a| a.events.as_slice());
        if events.is_empty() {
            return;
        }
        if self.tiny() {
            self.warn("SVG Tiny 1.2 has no event attributes: SVG Interactivity events were left out");
            return;
        }
        let mut seen = HashSet::new();
        for (event, script) in events {
            // Native data can name anything: only the panel's events are written, once each.
            if !SVG_EVENTS.contains(&event.as_str()) || !valid_xml_value(script) {
                self.warn("SVG Interactivity events with unknown names or invalid XML characters were left out of SVG");
                continue;
            }
            if !seen.insert(event.as_str()) {
                self.warn("Repeated SVG Interactivity events were written only once in SVG");
                continue;
            }
            out.push_str(&format!(" {event}=\"{}\"", xml_attr_escape(script)));
        }
    }

    /// `m` as an SVG `matrix(…)`. Its scale and skew multiply coordinates (an image's pixels among
    /// them), so they take four more decimals than a coordinate: art up to 10,000 units wide keeps
    /// its size within the rounding of one.
    pub(super) fn matrix(&self, m: Affine) -> String {
        let [a, b, c, d, e, f] = m.as_coeffs();
        let [a, b, c, d] = [a, b, c, d].map(|v| fmt_num(v, self.decimals.saturating_add(4)));
        format!("matrix({a} {b} {c} {d} {} {})", self.num(e), self.num(f))
    }

    /// How style properties are written: the styling option, but SVG Tiny has presentation
    /// attributes alone.
    pub(super) fn styling(&self) -> Styling {
        if self.tiny() { Styling::PresentationAttributes } else { self.opts.styling }
    }

    /// Style properties as attributes, an inline style, or a CSS class, per the styling option.
    pub(super) fn attrs(&mut self, props: &Props) -> String {
        if props.is_empty() {
            return String::new();
        }
        // An attribute of ours, which no style sheet takes.
        if let Some(at) = props.iter().position(|p| p.0 == crate::import::FACE) {
            let mut rest = props.clone();
            let (key, face) = rest.remove(at);
            return format!("{} {key}=\"{}\"", self.attrs(&rest), xml_escape(&face));
        }
        match self.styling() {
            Styling::PresentationAttributes => {
                // CSS-only properties go in a style attribute (SVG Tiny has none: left out), with
                // the CSS values of a hard-pixel request, which viewers ignore as attributes.
                let (style, attrs): (Vec<_>, Vec<_>) = props.iter().partition(|p| {
                    matches!(
                        p.0,
                        "mix-blend-mode"
                            | "isolation"
                            | "font-feature-settings"
                            | "font-variation-settings"
                            | "font-kerning"
                            | "font-optical-sizing"
                            | "text-decoration-skip-ink"
                            | "text-decoration-thickness"
                            | "text-underline-offset"
                    ) || css::hard_pixels_in_style(props, p)
                });
                let mut s: String = attrs.iter().map(|(k, v)| format!(" {k}=\"{}\"", xml_escape(v))).collect();
                if !style.is_empty() {
                    if self.tiny() {
                        self.warn(
                            "SVG Tiny 1.2 has no style sheets: blend modes, isolation, font features, font variation settings, optical sizes and the thickness and place of underlines and strikethroughs are left out",
                        );
                    } else {
                        s.push_str(&format!(" style=\"{}\"", xml_escape(&css::declarations(style))));
                    }
                }
                s
            }
            Styling::InlineStyle => format!(" style=\"{}\"", xml_escape(&css::declarations(props))),
            Styling::StyleEntities => format!(" style=\"&st{};\"", self.class(css::declarations(props))),
            Styling::InternalCss => {
                // The fill and stroke are also presentation attributes, which the style rule overrides
                // (https://www.w3.org/TR/SVG11/styling.html#UsingPresentationAttributes). A reader
                // that skips `<style>` otherwise takes their initial values: an opaque black fill
                // under the nonzero rule, also in unfilled shapes and holes, and no stroke (#10564).
                // So are the opacity, which a fill or stroke drawn as a group (outlines, brush art,
                // an image) has on that group, and `display`, which hides kept hidden art.
                let paint: String = props
                    .iter()
                    .filter(|(k, _)| k.starts_with("fill") || k.starts_with("stroke") || matches!(*k, "paint-order" | "opacity" | "display"))
                    .map(|(k, v)| format!(" {k}=\"{}\"", xml_escape(v)))
                    .collect();
                let i = self.class(css::declarations(props));
                format!("{paint} class=\"{}-{i}\"", super::CLASS_PREFIX_SLOT)
            }
        }
    }

    pub(super) fn class_prefix(&self) -> String {
        let mut prefix = "cls".to_owned();
        let mut suffix = 1;
        while self.user_class_prefixes.contains(&prefix) {
            prefix = format!("vc-{suffix}-cls");
            suffix += 1;
        }
        format!("{}{prefix}", self.id_prefix)
    }

    /// The 1-based number of a distinct declaration block (a CSS class or a style entity).
    fn class(&mut self, decl: String) -> usize {
        if let Some(&i) = self.class_ids.get(decl.as_str()) {
            return i;
        }
        let i = self.classes.len() + 1;
        self.class_ids.insert(decl.clone(), i);
        self.class_text += decl.len();
        self.classes.push(decl);
        i
    }

    /// `<metadata>`: the Dublin Core terms of File Info ([`ExportOptions::metadata`]), and with
    /// [`ExportOptions::preserve_editing`] the document's units and ruler guides and the native
    /// document with the [`body_hash`] of the markup around this element.
    pub(super) fn metadata(&self, out: &mut String, native: Option<(&[u8], String)>) {
        let settings = self.settings();
        if !self.opts.metadata && native.is_none() && settings.is_empty() {
            return;
        }
        let nl = if self.opts.minify { "" } else { "\n" };
        let mut line = |depth: usize, s: &str| {
            out.push_str(&self.indent(depth));
            out.push_str(s);
            out.push_str(nl);
        };
        line(1, "<metadata>");
        if self.opts.metadata {
            line(2, "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">");
            line(3, "<rdf:Description rdf:about=\"\">");
            for (term, value) in dublin_core(self.doc) {
                line(4, &format!("<dc:{term}>{}</dc:{term}>", xml_text(&value)));
            }
            line(3, "</rdf:Description>");
            line(2, "</rdf:RDF>");
        }
        for (depth, s) in &settings {
            line(*depth, s);
        }
        if let Some((bytes, hash)) = native {
            line(
                2,
                &format!(
                    "<vectorcraft:document xmlns:vectorcraft=\"{EDITING_NS}\" hash=\"{hash}\"><![CDATA[{}]]></vectorcraft:document>",
                    base64_encode(bytes)
                ),
            );
        }
        line(1, "</metadata>");
    }

    /// The `<vectorcraft:settings>` lines (depth, markup) that [`ExportOptions::preserve_editing`]
    /// writes beside the native document: the document's units and its ruler guides in SVG user
    /// units, which an import of the SVG as plain art restores when the native document is not
    /// used. With one artboard written, a guide of another artboard is left out, as is its art.
    /// With the bounds of all art written, every guide is kept, and artboard guides stay artboard
    /// guides only when the document has one artboard (the file holds one). None without Preserve
    /// Editing, and when there is nothing to keep (pixels with root dimensions that reopen in
    /// pixels, and no guides).
    fn settings(&self) -> Vec<(usize, String)> {
        let doc = self.doc;
        if !self.opts.preserve_editing {
            return vec![];
        }
        let keep_artboard = self.written_artboard().is_some() || doc.artboards.len() == 1;
        let guides = self.saved_guides();
        let root_reopens_in_pixels = self.opts.responsive || self.opts.units.is_none_or(|u| u == crate::SizeUnit::Px);
        if doc.units == vectorcraft_doc::Unit::Pixels && root_reopens_in_pixels && guides.is_empty() {
            return vec![];
        }
        let units = doc.units.key();
        let open = format!("<vectorcraft:settings xmlns:vectorcraft=\"{EDITING_NS}\" units=\"{units}\"");
        if guides.is_empty() {
            return vec![(2, format!("{open}/>"))];
        }
        let mut lines = vec![(2, format!("{open}>"))];
        for g in guides {
            let mut s = if g.slant().is_some() {
                // An angled guide keeps its line: its angle, and its distance from the file's origin square to it.
                let Some(line) = g.mapped(self.xf) else { continue };
                let pos = self.num(line.pos);
                match line.slant() {
                    Some(angle) => format!("<vectorcraft:guide orientation=\"angled\" position=\"{pos}\" angle=\"{angle}\""),
                    None => {
                        format!("<vectorcraft:guide orientation=\"{}\" position=\"{pos}\"", if line.vertical { "vertical" } else { "horizontal" })
                    }
                }
            } else {
                let at = self.xf * Point::new(g.pos, g.pos);
                let pos = self.num(if g.vertical { at.x } else { at.y });
                format!("<vectorcraft:guide orientation=\"{}\" position=\"{pos}\"", if g.vertical { "vertical" } else { "horizontal" })
            };
            if g.artboard.is_some() && keep_artboard {
                s.push_str(" artboard=\"true\"");
            }
            if let Some(name) = g.name.as_deref().filter(|name| valid_xml_value(name)) {
                s.push_str(&format!(" name=\"{}\"", xml_attr_escape(name)));
            }
            if g.hidden {
                s.push_str(" hidden=\"true\"");
            }
            if g.locked {
                s.push_str(" locked=\"true\"");
            }
            // The layer by its number or its name: the layers reopen as new objects.
            if let Some(mark) = g.layer.and_then(|id| self.guide_marks.get(&id)) {
                s.push_str(&format!(" layer-mark=\"{mark}\""));
            } else if let Some(name) = g.layer.and_then(|id| doc.node(id)).and_then(|n| n.name.as_deref()).filter(|n| valid_xml_value(n)) {
                s.push_str(&format!(" layer=\"{}\"", xml_attr_escape(name)));
            }
            s.push_str("/>");
            lines.push((3, s));
        }
        lines.push((2, "</vectorcraft:settings>".into()));
        lines
    }

    /// The id of the one artboard written, `None` for the bounds of all art.
    fn written_artboard(&self) -> Option<u32> {
        self.opts.artboard.and_then(|i| self.doc.artboards.get(i)).map(|a| a.id)
    }

    /// The ruler guides [`Self::settings`] keeps; none without Preserve Editing.
    fn saved_guides(&self) -> Vec<vectorcraft_doc::Guide> {
        if !self.opts.preserve_editing {
            return vec![];
        }
        let board = self.written_artboard();
        let mut guides = self.doc.ruler_guides();
        guides.retain(|g| g.pos.is_finite() && (board.is_none() || g.artboard.is_none_or(|a| Some(a) == board)));
        guides
    }

    pub(super) fn path_d(&self, p: &PathData, m: Affine) -> String {
        Self::write_path_data(p, m, self.decimals)
    }

    pub(super) fn write_path_data(p: &PathData, m: Affine, dec: u8) -> String {
        let mut s = String::new();
        // Each point as "x y", appended in place (no string per number or per point).
        let pt = |s: &mut String, p: Point| {
            let p = m * p;
            crate::push_num(s, p.x, dec);
            s.push(' ');
            crate::push_num(s, p.y, dec);
        };
        for sp in &p.subpaths {
            let n = sp.anchors.len();
            if n == 0 {
                continue;
            }
            if !s.is_empty() {
                s.push(' ');
            }
            s.push('M');
            pt(&mut s, sp.anchors[0].p);
            for i in 0..sp.segment_count() {
                let (a, b) = (&sp.anchors[i], &sp.anchors[(i + 1) % n]);
                if sp.segment_is_line(i) {
                    if sp.closed && i == n - 1 {
                        break;
                    }
                    s.push_str(" L");
                    pt(&mut s, b.p);
                } else {
                    s.push_str(" C");
                    pt(&mut s, a.h_out);
                    s.push(' ');
                    pt(&mut s, b.h_in);
                    s.push(' ');
                    pt(&mut s, b.p);
                }
            }
            if sp.closed {
                s.push_str(" Z");
            }
        }
        s
    }

    /// `p` written with `m` as the SVG basic shape it exactly is, as the reference app's SVG
    /// export writes simple shapes (#4652): an axis-aligned `<rect>`, `<circle>` or `<ellipse>`,
    /// a `<line>`, or a `<polygon>`/`<polyline>` of straight segments. The element name and its
    /// geometry attributes, at the written precision; `None` keeps `<path>`. `<rect>` and
    /// `<ellipse>` start their outline elsewhere than the path, so with a `dashed` stroke a
    /// rectangle is a `<polygon>` and an ellipse stays `<path>`.
    /// Sources: an Illustrator ellipse is an `ellipse` tag unless an anchor is added
    /// (<https://community.adobe.com/t5/illustrator-discussions/trouble-exporting-shape-with-points-to-svg/td-p/10720325>);
    /// rectangles export as `<rect>` and `<polygon>`
    /// (<https://community.adobe.com/t5/illustrator-discussions/force-svg-export-using-all-lt-rect-gt/td-p/11282378>);
    /// a triangle without curves exports as a polygon (<https://hackaday.io/project/170755/log/175565>).
    pub(super) fn basic_shape(&self, p: &PathData, m: Affine, dashed: bool) -> Option<(&'static str, String)> {
        let [sp] = p.subpaths.as_slice() else { return None };
        if !(0..sp.segment_count()).all(|i| sp.segment_is_line(i)) {
            return self.ellipse_shape(sp, m).filter(|_| !dashed);
        }
        let pts: Vec<Point> = sp.anchors.iter().map(|a| m * a.p).collect();
        if sp.closed && !dashed && pts.len() == 4 {
            // The corners as written, so the rectangle's numbers are the path's own.
            let snap = |v: f64| self.num(v).parse::<f64>().unwrap_or(v);
            let corners: Vec<Point> = pts.iter().map(|q| Point::new(snap(q.x), snap(q.y))).collect();
            if let Some(r) = axis_rect(&corners) {
                let (x, y, w, h) = (self.num(r.x0), self.num(r.y0), self.num(r.width()), self.num(r.height()));
                return Some(("rect", format!(" x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\"")));
            }
        }
        let points = |tag: &'static str| {
            let mut s = String::from(" points=\"");
            for (i, q) in pts.iter().enumerate() {
                if i > 0 {
                    s.push(' ');
                }
                crate::push_num(&mut s, q.x, self.decimals);
                s.push(',');
                crate::push_num(&mut s, q.y, self.decimals);
            }
            s.push('"');
            Some((tag, s))
        };
        match (sp.closed, pts.as_slice()) {
            (false, [a, b]) => {
                let (x1, y1, x2, y2) = (self.num(a.x), self.num(a.y), self.num(b.x), self.num(b.y));
                // A line of zero length as written keeps `<path>`: renderers disagree on its caps.
                ((&x1, &y1) != (&x2, &y2)).then(|| ("line", format!(" x1=\"{x1}\" y1=\"{y1}\" x2=\"{x2}\" y2=\"{y2}\"")))
            }
            (false, [_, _, _, ..]) => points("polyline"),
            (true, [_, _, _, ..]) => points("polygon"),
            _ => None,
        }
    }

    /// A closed 4-anchor subpath that is an axis-aligned ellipse drawn the standard way (each
    /// quarter a cubic with handles [`KAPPA`] of the radii long), within the written precision:
    /// `<circle>` when its radii are written the same, else `<ellipse>`.
    fn ellipse_shape(&self, sp: &SubPath, m: Affine) -> Option<(&'static str, String)> {
        let tol = 10f64.powi(-i32::from(self.decimals));
        let (anchors, closed) = (sp.anchors.contiguous(), sp.closed);
        let [a0, a1, a2, a3] = &*anchors else { return None };
        let [p0, p1, p2, p3] = [a0.p, a1.p, a2.p, a3.p].map(|p| m * p);
        let c = p0.midpoint(p2);
        let near = |a: f64, b: f64| (a - b).abs() <= tol;
        // Opposite anchors share the centre: one pair on the horizontal axis, the other on the vertical.
        let (rx, ry) = if near(p0.y, c.y) && near(p1.x, c.x) {
            ((p0.x - c.x).abs(), (p1.y - c.y).abs())
        } else if near(p0.x, c.x) && near(p1.y, c.y) {
            ((p1.x - c.x).abs(), (p0.y - c.y).abs())
        } else {
            return None;
        };
        let quarters = anchors.iter().zip(anchors.iter().cycle().skip(1)).all(|(a, b)| {
            let (pa, pb) = (m * a.p, m * b.p);
            (m * a.h_out).distance(pa + (pb - c) * KAPPA) <= tol && (m * b.h_in).distance(pb + (pa - c) * KAPPA) <= tol
        });
        if !closed || c.distance(p1.midpoint(p3)) > tol || rx <= tol || ry <= tol || !quarters {
            return None;
        }
        let (cx, cy, rx, ry) = (self.num(c.x), self.num(c.y), self.num(rx), self.num(ry));
        Some(if rx == ry {
            ("circle", format!(" cx=\"{cx}\" cy=\"{cy}\" r=\"{rx}\""))
        } else {
            ("ellipse", format!(" cx=\"{cx}\" cy=\"{cy}\" rx=\"{rx}\" ry=\"{ry}\""))
        })
    }

    /// Note `w`, once, about something of the document that the file leaves out or that reaches
    /// it changed ([`crate::Output::warnings`]). A note about an option goes to [`Self::note_setting`].
    pub(super) fn warn(&mut self, w: &str) {
        if !self.warnings.iter().any(|x| x == w) {
            self.warnings.push(w.to_string());
        }
    }

    /// Note how many CMYK, Lab and spot colors [`Self::note_color`] saw written as sRGB, in one
    /// warning; nothing when there were none.
    pub(super) fn warn_converted_colors(&mut self) {
        let w = match self.converted_colors.len() {
            0 => return,
            1 => "SVG has only RGB colors: 1 CMYK, Lab or spot color is written as sRGB".to_string(),
            n => format!("SVG has only RGB colors: {n} CMYK, Lab or spot colors are written as sRGB"),
        };
        self.warn(&w);
    }

    /// Note `w`, once, about an option that wasn't applied or was applied another way while the
    /// art reaches the file as it looks ([`crate::Output::setting_notes`]).
    pub(super) fn note_setting(&mut self, w: &str) {
        if !self.setting_notes.iter().any(|x| x == w) {
            self.setting_notes.push(w.to_string());
        }
    }
}

/// An element that has both its own classes and a generated `cls-N` would write `class` twice:
/// join the two into one attribute (the first, the object's own, comes first).
fn merge_class_attrs(s: &str) -> std::borrow::Cow<'_, str> {
    const KEY: &str = " class=\"";
    let tag_end = s.find('>').unwrap_or(s.len());
    let tag = s.get(..tag_end).unwrap_or(s);
    let Some(first) = tag.find(KEY) else { return s.into() };
    let first_val = first + KEY.len();
    let Some(first_len) = tag.get(first_val..).and_then(|t| t.find('"')) else { return s.into() };
    let first_end = first_val + first_len;
    let Some(second) = tag.get(first_end..).and_then(|t| t.find(KEY)).map(|i| i + first_end) else { return s.into() };
    let second_val = second + KEY.len();
    let Some(second_len) = tag.get(second_val..).and_then(|t| t.find('"')) else { return s.into() };
    let second_end = second_val + second_len;
    let (Some(b), Some(head), Some(mid), Some(rest)) =
        (s.get(second_val..second_end), s.get(..first_end), s.get(first_end + 1..second), s.get(second_end + 1..))
    else {
        return s.into();
    };
    format!("{head} {b}\"{mid}{rest}").into()
}

/// The rectangle whose corners `q` are, in order either way round, with its edges alternately
/// horizontal and vertical and none of zero length (`<rect>` doesn't draw an empty one).
fn axis_rect(q: &[Point]) -> Option<Rect> {
    let [a, b, c, d] = *q else { return None };
    let h = |p: Point, q: Point| p.y == q.y && p.x != q.x;
    let v = |p: Point, q: Point| p.x == q.x && p.y != q.y;
    ((h(a, b) && v(b, c) && h(c, d) && v(d, a)) || (v(a, b) && h(b, c) && v(c, d) && h(d, a))).then(|| Rect::from_points(a, c))
}
