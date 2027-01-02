use super::budget::first_ids;
use super::convert::{MADE_UP_ID, href};
use super::layers::{GUIDE_LAYER, INKSCAPE, marked_layer};
use super::linked_uses::is_inherited;
use super::{
    Cow, ForeignAttribute, HashMap, HashSet, ImportOptions, MAX_SVG_SCRIPTS, Node, SVG_EVENTS, SVG_NS, XNode, css, css_transform, depth, files,
    outlined, roxmltree, server_transform, symbol_units, vector_effect,
};
use crate::export::KnockoutMark;
use std::collections::hash_map::Entry;

mod empty_layers;
mod id_styles;
mod shown_links;
pub(super) use id_styles::{root_style, styles_room, styles_room_after};
mod zero_size;
use zero_size::{Room, ZeroSize};

/// The warning for elements that one entity makes and that need different attributes.
pub(super) const ONE_LOOK: &str = "art that an XML entity repeats has the same look in each place";

/// What usvg would lose, found in the XML before it runs ([`prepass`]).
#[derive(Default)]
pub(super) struct Found {
    /// The URL of each `<a href>`'s group, by its id and by that of the clip path or mask that marks it
    /// ([`shown_links`]).
    pub(super) links: HashMap<String, String>,
    /// Ids of the undisplayed objects shown for usvg: they come back hidden.
    pub(super) hidden: HashSet<String>,
    /// Those of the `<g>`s that undisplayed nested `<svg>`s and `<switch>`es were put in ([`hidden_objects`]).
    pub(super) hidden_wraps: HashSet<String>,
    /// Do style rules have to go in the elements' `style` attributes for the undisplayed objects shown, the
    /// links marked, or the lengths written in symbols?
    moves_rules: bool,
    /// The `<symbol>` id each `<use>` of a symbol shows, by the `<use>`'s id.
    pub(super) uses: HashMap<String, String>,
    /// Ids of the `<use>`s of an `<image>` our export put in the `<defs>` for several of them
    /// ([`SHARED_IMAGE`](crate::export::SHARED_IMAGE)).
    pub(super) shared_images: HashSet<String>,
    /// Ids of the `<use>`s that show a text, which are no layers ([`text_uses`]).
    pub(super) text_uses: HashSet<String>,
    /// The files `<image>` elements link to.
    pub(super) files: files::Files,
    /// Ids of the shapes whose strokes don't scale ([`vector_effect`]).
    pub(super) non_scaling: HashSet<String>,
    /// Ids of those that can't always keep such a stroke, with an empty one for their copies.
    pub(super) non_scaling_lost: HashSet<String>,
    /// The `data-*` attributes of elements, by id ([`user_data`]).
    pub(super) data: HashMap<String, Extras>,
    /// The event attributes of elements, by id ([`user_events`]).
    pub(super) events: HashMap<String, Vec<(String, String)>>,
    /// The attributes of elements in other applications' namespaces, by id ([`foreign`]).
    pub(super) foreign: HashMap<String, Vec<ForeignAttribute>>,
    /// The JavaScript files `<script>` elements link to ([`linked_scripts`]).
    pub(super) scripts: Vec<String>,
    /// Ids of the `<g>` elements marked as layers ([`marked_layer`]).
    pub(super) sublayers: HashSet<String>,
    /// The id of the clip path that keeps layers in the tree while clipping away all their art.
    pub(super) empty_layer_clip: Option<String>,
    /// The numbers on the `<g>` elements of the layers that saved guides name by number
    /// ([`GUIDE_LAYER`]), by the element's id.
    pub(super) guide_marks: HashMap<String, String>,
    /// The marks on the `<g>` elements of knockout groups ([`KNOCKOUT`](crate::export::KNOCKOUT)) in
    /// a file that is as our export wrote it, by the element's id. For those in a `<symbol>`, whose
    /// ids usvg drops, by the id of the `<mask>` that [`mark_in_symbol`] gives them.
    pub(super) knockouts: HashMap<String, KnockoutMark>,
    /// Ids of the `<circle>` and `<ellipse>` elements, which come back as the ellipse VectorCraft
    /// draws ([`drawn_ellipse`](super::convert::drawn_ellipse)).
    pub(super) ellipses: HashSet<String>,
    /// Ids of the open paths our export marked as unpainted ([`UNPAINTED`](crate::export::UNPAINTED)).
    pub(super) unpainted: HashSet<String>,
    /// Ids of the clip paths of the groups our export marked as not isolated ([`mixing`]).
    pub(super) mixing: HashSet<String>,
    /// The SVG that the text import reads styles from: without the tracking IDs, and without the lengths
    /// written in symbols for usvg ([`symbol_units`]), so style sheets match the attributes of the file.
    pub(super) text_source: Option<String>,
    pub(super) warnings: Vec<String>,
}

/// Declarations added to the `style` of an element ([`Edits::style`]).
#[derive(Clone)]
struct AddedStyle {
    /// The element they are for: of those that an entity repeats, the first that is given one.
    of: roxmltree::NodeId,
    /// Where they go.
    at: usize,
    /// Does the element have a `style` attribute?
    has_style: bool,
    /// The declarations, XML-escaped.
    declarations: String,
}

/// Changes to the SVG text: `(range, replacement)`, an empty range inserting. An element in the value of an
/// entity is written once for all the elements that the entity makes of it, so it is known here by where it
/// starts in the text.
#[derive(Clone, Default)]
pub(crate) struct Edits {
    list: Vec<(std::ops::Range<usize>, String)>,
    /// These edits assign tracking IDs, and put elements in groups with one ([`Wrap`]).
    id_edits: Vec<(std::ops::Range<usize>, String)>,
    /// The ids made up so far, by where the element starts.
    ids: HashMap<usize, String>,
    /// The numbers `n` of the `{MADE_UP_ID}n` the file names (as an element's id, in a style
    /// sheet's `#id` selector or in a `#id` link to no element), read when the first id is made up.
    taken: Option<HashSet<usize>>,
    /// The number the next made-up id is tried with: the numbers below it are made up or taken.
    next: usize,
    /// Declarations added to elements' `style`s, by where the element starts.
    styles: HashMap<usize, AddedStyle>,
    /// The properties whose declaration in `styles` takes the place of all others for the element
    /// ([`id_styles::preserve_within`] leaves those out).
    replaced: HashSet<(roxmltree::NodeId, &'static str)>,
    /// Where [`Edits::once`] has put a text and what for, with the text's place in `list`.
    placed: HashMap<(usize, String), usize>,
    /// What the rules of each kind set on the first of the elements that start at a place ([`Edits::compare`]).
    compared: HashMap<(usize, &'static str), String>,
    /// Did [`Edits::once`] leave out a text that differs from the one written, or [`Edits::compare`] find
    /// declarations that differ?
    differs: bool,
    /// Have the rules gone in the elements' `style`s, with the sheets emptied ([`id_styles::preserve_within`])?
    moved: bool,
    /// The bytes of the texts [`Edits::once`] and [`Edits::style`] left out.
    again: usize,
}

#[cfg(test)]
thread_local! {
    /// The numbers [`Edits::id`] has tried for a made-up id on this thread, taken or not: the
    /// work of making up ids.
    static TRIED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count one number tried for a made-up id in [`TRIED`]; nothing outside tests.
fn tried() {
    #[cfg(test)]
    TRIED.set(TRIED.get() + 1);
}

impl Edits {
    pub(super) fn insert(&mut self, at: usize, text: String) {
        self.list.push((at..at, text));
    }

    /// The id of element `n` (in `svg`), made up and written in when it has none. A made-up id is
    /// one the file does not name ([`named_made_up_ids`]).
    pub(super) fn id(&mut self, svg: &str, n: XNode) -> String {
        if let Some(id) = n.attribute("id").filter(|id| !id.is_empty()) {
            return id.to_string();
        }
        if let Some(id) = self.ids.get(&n.range().start) {
            return id.clone();
        }
        let id = self.made_up(n.document());
        match n.attributes().find(|a| a.name() == "id" && a.namespace().is_none()) {
            Some(a) => self.id_edits.push((a.range_value(), id.clone())),
            None => {
                let at = tag_name_end(svg, n);
                self.id_edits.push((at..at, format!(" id=\"{id}\"")));
            }
        }
        self.ids.insert(n.range().start, id.clone());
        id
    }

    /// A made-up id that `xml` does not name and that wasn't made up before.
    fn made_up(&mut self, xml: &roxmltree::Document) -> String {
        let taken = self.taken.get_or_insert_with(|| named_made_up_ids(xml));
        tried();
        while taken.contains(&self.next) {
            self.next += 1;
            tried();
        }
        let id = format!("{MADE_UP_ID}{}", self.next);
        self.next += 1;
        id
    }

    /// Set attribute `name` of element `n` (in `svg`) to `value` (XML-escaped already).
    pub(crate) fn set(&mut self, svg: &str, n: XNode, name: &str, value: &str) {
        match n.attributes().find(|a| a.name() == name && a.namespace().is_none()) {
            Some(a) => self.set_value(a, value),
            None => self.add(svg, n, name, format!(" {name}=\"{value}\"")),
        }
    }

    /// Write `text`, the attribute `name` that element `n` (in `svg`) doesn't have, in its start tag.
    pub(super) fn add(&mut self, svg: &str, n: XNode, name: &str, text: String) {
        let at = tag_name_end(svg, n);
        self.once(at, name, at..at, text);
    }

    /// Put the elements `text` at the end of what element `n` (in `svg`) holds.
    fn append_in(&mut self, svg: &str, n: XNode, text: &str) {
        let range = n.range();
        let written = svg.get(range.clone()).unwrap_or_default();
        if !n.has_children() && written.ends_with("/>") {
            let name = svg.get(range.start + 1..tag_name_end(svg, n)).unwrap_or_default();
            self.replace(range.end - 2..range.end, format!(">{text}</{name}>"));
        } else if let Some(end) = written.rfind("</") {
            self.insert(range.start + end, text.to_string());
        }
    }

    /// Put `text` (XML-escaped already) in place of `range`.
    pub(super) fn replace(&mut self, range: std::ops::Range<usize>, text: String) {
        self.list.push((range, text));
    }

    /// Put `text` (XML-escaped already) in place of `range`, for `what` of the element or text at `at`,
    /// where an entity may repeat it: only the first of the texts for one `what` at one place is written.
    /// [`Edits::apply_counting`] counts the others.
    pub(super) fn once(&mut self, at: usize, what: &str, range: std::ops::Range<usize>, text: String) {
        match self.placed.entry((at, what.to_string())) {
            Entry::Vacant(place) => {
                place.insert(self.list.len());
                self.list.push((range, text));
            }
            Entry::Occupied(place) => {
                self.differs |= self.list.get(*place.get()).is_some_and(|(_, written)| *written != text);
                self.again += text.len();
            }
        }
    }

    /// Set the value of attribute `a` to `value` (XML-escaped already).
    pub(crate) fn set_value(&mut self, a: roxmltree::Attribute, value: &str) {
        let range = a.range_value();
        if range.is_empty() {
            // Nothing is replaced, so a second text would go beside the first.
            self.once(range.start, "", range, value.to_string());
        } else {
            self.list.push((range, value.to_string()));
        }
    }

    /// Add the declaration `decl` (XML-escaped already) to the `style` of element `n` (in `svg`),
    /// after the ones already there (so it wins over them and over style sheet rules). What several of the
    /// elements that an entity repeats are given is written once.
    fn style(&mut self, svg: &str, n: XNode, decl: &str) {
        let written = n.attributes().find(|a| a.name() == "style" && a.namespace().is_none());
        let added = self.styles.entry(n.range().start).or_insert_with(|| AddedStyle {
            of: n.id(),
            at: written.map_or_else(|| tag_name_end(svg, n), |a| a.range_value().end),
            has_style: written.is_some(),
            declarations: String::new(),
        });
        if added.of != n.id() && holds_declarations(&added.declarations, decl) {
            self.again += decl.len();
            return;
        }
        // usvg reads nothing of a `style` that starts with a `;`.
        if !added.declarations.is_empty() || written.is_none_or(|a| !a.value().trim().is_empty()) {
            added.declarations.push(';');
        }
        added.declarations.push_str(decl);
    }

    /// Note the `declarations` that the rules of a `kind` set on element `n`: a conflict when they differ from
    /// those of another element that the same entity makes, as the text holds one `style` for both.
    fn compare(&mut self, n: XNode, kind: &'static str, declarations: &str) {
        let start = n.range().start;
        if start >= n.document().root_element().range().start {
            return;
        }
        match self.compared.entry((start, kind)) {
            Entry::Vacant(first) => {
                first.insert(declarations.to_string());
            }
            Entry::Occupied(first) => self.differs |= first.get() != declarations,
        }
    }

    /// Is something replaced or added twice, by different texts (where an entity stands for the element)?
    pub(super) fn conflict(&self) -> bool {
        let mut made = HashMap::new();
        self.differs || self.list.iter().filter(|(r, _)| !r.is_empty()).any(|(r, text)| made.insert(r.start, text).is_some_and(|other| other != text))
    }

    /// The bytes of the texts replaced and inserted, for edits that are given up.
    pub(super) fn bytes(&self) -> usize {
        self.list.iter().map(|(_, text)| text.len()).sum::<usize>() + self.again
    }

    /// Does a `style` value replaced by `preserve_matches` (list entries from `first` on), or a new
    /// `style` attribute, have too many parts? XML escapes can add parts to this count.
    fn has_too_many_style_parts(&self, first: usize) -> bool {
        use super::budget::{attribute_parts, max_style_parts};

        let most = max_style_parts();
        let past = |text: &str| text.len() > most && attribute_parts(text) > most;
        // Additions to existing attributes left here are on elements no rule matched.
        self.list.iter().skip(first).any(|(_, text)| past(text)) || self.styles.values().any(|added| !added.has_style && past(&added.declarations))
    }

    /// `svg` with the edits made; overlapping ones and ranges off character boundaries are
    /// skipped.
    pub(super) fn apply(self, svg: &str) -> Cow<'_, str> {
        self.apply_counting(svg).0
    }

    /// [`Edits::apply`], with the bytes of the texts it doesn't write: those for an element an entity
    /// repeats, past the first time.
    pub(super) fn apply_counting(mut self, svg: &str) -> (Cow<'_, str>, usize) {
        self.list.append(&mut self.id_edits);
        for AddedStyle { at, has_style, declarations, .. } in std::mem::take(&mut self.styles).into_values() {
            let text = if has_style { declarations } else { format!(" style=\"{}\"", declarations.strip_prefix(';').unwrap_or(&declarations)) };
            self.insert(at, text);
        }
        if self.list.is_empty() {
            return (svg.into(), self.again);
        }
        super::text::quote_for_entities(svg, &mut self.list);
        // Stable: inserts at one place keep their order.
        self.list.sort_by_key(|(r, _)| (r.start, r.end));
        let mut out = String::with_capacity(svg.len() + self.list.iter().map(|(_, t)| t.len()).sum::<usize>());
        let (mut last, mut again) = (0, self.again);
        for (r, text) in self.list {
            let (Some(part), Some(_)) = (svg.get(last..r.start), svg.get(r.clone())) else {
                again += text.len();
                continue;
            };
            out.push_str(part);
            out.push_str(&text);
            last = r.end;
        }
        out.push_str(svg.get(last..).unwrap_or(""));
        (out.into(), again)
    }
}

/// Does the text `all` of a `style` hold the declarations `some`, from the start of a declaration to the end
/// of one?
fn holds_declarations(all: &str, some: &str) -> bool {
    all.match_indices(some).any(|(at, _)| {
        let (before, after) = (all.get(..at).unwrap_or_default(), all.get(at + some.len()..).unwrap_or_default());
        (before.is_empty() || before.ends_with(';')) && (after.is_empty() || after.starts_with(';') || some.ends_with(';'))
    })
}

/// The number after each [`MADE_UP_ID`] followed by digits in the attribute values and text of
/// `xml`, read with their character references decoded (numbers too large for a `usize` left out).
fn named_made_up_ids(xml: &roxmltree::Document) -> HashSet<usize> {
    fn numbers(s: &str) -> impl Iterator<Item = usize> + '_ {
        s.match_indices(MADE_UP_ID).filter_map(|(at, _)| {
            let rest = s.get(at + MADE_UP_ID.len()..)?;
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            rest.get(..digits)?.parse().ok()
        })
    }
    // Most values are too short to name one, and a search costs more than its length.
    let names = |s: &&str| s.len() > MADE_UP_ID.len();
    let mut taken = HashSet::new();
    for n in xml.descendants() {
        taken.extend(n.attributes().map(|a| a.value()).filter(names).flat_map(numbers));
        taken.extend(n.text().filter(|_| n.is_text()).filter(names).into_iter().flat_map(numbers));
    }
    taken
}

/// usvg reads `<a href>` and `<use>` as plain groups, drops what isn't displayed and reads linked
/// files on its own. Before it runs, the SVG is changed so that what we keep can be found:
/// * every `<a href>` and every `<use>` of a `<symbol>` gets an id when it has none
///   ([`MADE_UP_ID`]…), recorded with its URL or symbol; an `<a href>` that a `<use>` shows gets a clip path or
///   a mask too, whose id is recorded with its URL ([`shown_links`]);
/// * so does every `<use>` of a text that can stand beside layers ([`text_uses`]);
/// * undisplayed objects (`display: none`, as Save writes hidden layers) are shown and recorded,
///   to come back hidden; one something links to (a `<use>` template) stays as it is; an undisplayed
///   nested `<svg>` or `<switch>` goes in a `<g>` recorded for it ([`hidden_objects`]), with up to
///   `room` of them in one another;
/// * shapes with a non-scaling stroke get an id when they have none, recorded ([`vector_effect`]);
/// * top-level layers that usvg would leave out get what keeps them in its tree ([`empty_layers`]);
/// * objects with event attributes get an id when they have none, recorded with them
///   ([`user_events`]), and the `<script>` links are recorded ([`linked_scripts`]);
/// * so do objects with attributes in other applications' namespaces ([`foreign`]);
/// * so do the groups our export marked for knockout groups ([`KnockoutMark`]), recorded when the
///   file is as export wrote it (`intact`, [`crate::export::knockouts_intact`]); those in a
///   `<symbol>` get a mask instead ([`mark_in_symbol`]);
/// * so do `<circle>` and `<ellipse>` elements, recorded: usvg makes their arcs into a varying
///   number of curves, and they come back as the ellipse VectorCraft draws (not in a file whose
///   style sheet has an attribute selector);
/// * the Inner Glows and Feathers our export wrote from the outline of their art get the filter that
///   those of other art have ([`outlined`]);
/// * linked files are read, and the data URLs of `<image>` and `<feImage>` elements are each
///   changed to a key that the resolver decodes once ([`files`]);
/// * the percentages that place and size art in a `<symbol>` with a `viewBox`, but not a text, become
///   numbers, and missing or unreadable sides of an `<svg>` or `<use>` of another symbol take the
///   sides of the `viewBox` ([`symbol_units`]);
/// * a gradient or pattern that takes its transform over from the one it links to gets it as its own
///   ([`server_transform`]);
/// * what style sheet rules with a `:not()` or a `:root` set goes in `style` attributes ([`not_rules`]);
/// * so does what all the rules set, when the text import may copy what `<use>`s show
///   ([`needs_inline_styles`](super::text::needs_inline_styles)).
///
/// Whether each is there at all is read from `markers`: `svg` with its data URLs left out
/// ([`depth::prescan`]), so an embedded picture isn't searched a dozen times. The edits are made
/// in `svg` itself. `read` is what was read of linked files already.
pub(super) fn prepass<'s>(
    svg: &'s str,
    markers: &str,
    xml: &roxmltree::Document,
    opts: &ImportOptions,
    read: files::Spent,
    intact: bool,
    room: usize,
) -> Result<(Cow<'s, str>, Found), crate::SvgError> {
    let mut found = Found::default();
    // (`:` for prefixed elements such as `<svg:image>`.)
    let css_transform = has_css_transform(markers);
    let not = markers.contains(":not(") || markers.as_bytes().windows(5).any(|w| w.eq_ignore_ascii_case(b":root"));
    let server_transforms = ["gradientTransform", "patternTransform"].iter().any(|t| markers.contains(t));
    let events = SVG_EVENTS.iter().any(|e| markers.contains(e));
    let foreign_attrs = markers.contains("xmlns:") && has_foreign_attributes(xml);
    let attribute_selectors = has_attribute_selectors(xml);
    let ellipses = !attribute_selectors && ["<circle", ":circle", "<ellipse", ":ellipse"].iter().any(|t| markers.contains(t));
    let zero_size = ZeroSize::find(xml);
    let empty_clips = empty_layers::empty_clip_paths(markers, xml);
    if zero_size.is_empty()
        && !css_transform
        && empty_clips.is_empty()
        && !not
        && !server_transforms
        && !events
        && !foreign_attrs
        && !ellipses
        && !["<a", "display", "<use", ":use", "<image", ":image", "feImage", vector_effect::NON_SCALING, "data-", "class", "groupmode", "script"]
            .iter()
            .any(|t| markers.contains(t))
    {
        return Ok((svg.into(), found));
    }
    let mut edits = Edits::default();
    let elements = || xml.descendants().filter(|n| n.is_element());
    for a in elements().filter(|n| n.tag_name().name() == "a") {
        if let Some(url) = href(a) {
            found.links.insert(edits.id(svg, a), url.to_string());
        }
    }
    if markers.contains("data-") || markers.contains("class") {
        let generated = xml
            .root_element()
            .attribute(crate::export::GENERATED_CLASSES)
            .and_then(|marker| marker.rsplit_once(':'))
            .and_then(|(prefix, count)| count.parse::<usize>().ok().map(|count| (prefix, count)));
        for e in elements().filter(|e| OBJECT_ELEMENTS.contains(&e.tag_name().name())) {
            let data = user_data(e);
            let classes = user_classes(e, generated);
            if !data.is_empty() || !classes.is_empty() {
                found.data.insert(edits.id(svg, e), (data, classes));
            }
        }
    }
    if markers.contains(crate::export::MIXES) {
        found.mixing = mixing(svg, xml, &mut edits);
    }
    let _ = outlined::reopen(svg, xml, &mut edits, false);
    let link_depth = shown_links::mark(svg, xml, &mut edits, &mut found, room);
    let room = room.saturating_sub(link_depth);
    if foreign_attrs {
        found.foreign = foreign_attributes(svg, xml, &mut edits, &mut found.warnings);
    }
    if events {
        for e in elements().filter(|e| EVENT_ELEMENTS.contains(&e.tag_name().name())) {
            let events = user_events(e);
            if !events.is_empty() {
                found.events.insert(edits.id(svg, e), events);
            }
        }
    }
    if ellipses {
        for e in elements().filter(|e| matches!(e.tag_name().name(), "circle" | "ellipse")) {
            found.ellipses.insert(edits.id(svg, e));
        }
    }
    if markers.contains(crate::export::UNPAINTED) {
        for e in elements().filter(|e| e.has_attribute(crate::export::UNPAINTED)) {
            found.unpainted.insert(edits.id(svg, e));
        }
    }
    if markers.contains("script") {
        found.scripts = linked_scripts(xml, &mut found.warnings);
    }
    let root_start = xml.root_element().range().start;
    // An id is not written into the value of an entity, whose quotes it could end.
    let named = |g: &XNode| g.range().start >= root_start || g.attribute("id").is_some_and(|id| !id.is_empty());
    found.sublayers = elements().filter(|g| marked_layer(*g)).filter(named).map(|g| edits.id(svg, g)).collect();
    let guide_layers =
        elements().filter(|g| g.tag_name().name() == "g" && g.range().start >= root_start).filter_map(|g| Some((g, g.attribute(GUIDE_LAYER)?)));
    found.guide_marks = guide_layers.map(|(g, mark)| (edits.id(svg, g), mark.to_string())).collect();
    let room = room.saturating_sub(empty_layers::keep(svg, markers, xml, &empty_clips, &mut edits, &mut found, room));
    if intact {
        found.knockouts = knockout_marks(svg, xml, &mut edits);
    }
    let symbols: HashSet<&str> = elements().filter(|n| n.tag_name().name() == "symbol").filter_map(|n| n.attribute("id")).collect();
    for u in elements().filter(|n| n.tag_name().name() == "use") {
        if let Some(sym) = href(u).and_then(|h| h.strip_prefix('#')).filter(|s| symbols.contains(s)) {
            found.uses.insert(edits.id(svg, u), sym.to_string());
        }
    }
    if markers.contains(crate::export::SHARED_IMAGE) {
        found.shared_images = shared_images(xml);
    }
    found.text_uses = text_uses(svg, xml, &mut edits);
    let (display, non_scaling) = (markers.contains("display"), markers.contains(vector_effect::NON_SCALING));
    let mut hidden = Hidden::default();
    if display || non_scaling || not {
        let css = css::Styles::new(xml);
        // First: an undisplayed object shown for usvg is shown after these.
        if not && css.has_not_rules() {
            let mut unlimited = usize::MAX;
            not_rules(svg, xml, &css, &mut edits, &mut unlimited);
        }
        if display {
            hidden = hidden_objects(svg, xml, &css, &zero_size.svg_ids(), &mut edits, &mut found, room);
        }
        if non_scaling {
            vector_effect::find(svg, xml, &css, &mut edits, &mut found);
        }
    }
    let room = Room { depth: room.saturating_sub(hidden.depth), limit: super::MAX_ELEMENT_DEPTH.saturating_sub(link_depth), styles: styles_room() };
    found.moves_rules |= zero_size.leave_out(svg, xml, &hidden.wrapped, room, &mut edits, &mut found.warnings);
    found.files = files::Files::read(svg, xml, opts, read, &mut edits, &mut found.warnings);
    let mut symbol_edits = Edits::default();
    if !symbols.is_empty() {
        symbol_units::rewrite(svg, xml, &symbols, &mut symbol_edits);
        found.moves_rules |= !symbol_edits.list.is_empty() && attribute_selectors;
    }
    if server_transforms {
        server_transform::write_inherited(svg, xml, &mut edits);
    }
    if css_transform {
        edits.list.extend(css_transform::rewrites(svg, xml));
    }
    let marked = rules_must_move(xml, attribute_selectors, &edits, &found);
    inline_styles(svg, xml, marked, &mut edits, &mut found)?;
    edits.list.extend(symbol_edits.list);
    edits.differs |= symbol_edits.differs;
    edits.again += symbol_edits.again;
    warn_of_shared_text(xml, &edits, &hidden.shown_elsewhere, &mut found.warnings);
    Ok((edits.apply(svg), found))
}

/// Warns about what `edits` cannot keep of the elements that an entity repeats: `shown_elsewhere`, the hidden
/// ones ([`hidden_objects`]), and the look of each place.
fn warn_of_shared_text(xml: &roxmltree::Document, edits: &Edits, shown_elsewhere: &[XNode], warnings: &mut Vec<String>) {
    if id_styles::leaves_out_any(xml, edits, shown_elsewhere) {
        warnings.push("hidden art was left out: an XML entity shows it elsewhere too".into());
    }
    if edits.differs {
        warnings.push(ONE_LOOK.into());
    }
}

/// Write what the style sheets set in `style` attributes when what is written here could change what
/// they match (`marked`), or the text import may copy what `<use>`s show.
fn inline_styles(svg: &str, xml: &roxmltree::Document, marked: bool, edits: &mut Edits, found: &mut Found) -> Result<(), crate::SvgError> {
    if !marked && !super::text::needs_inline_styles(xml) {
        return Ok(());
    }
    if xml.descendants().any(|n| n.is_element() && matches!(n.tag_name().name(), "text" | "flowRoot")) {
        let text_edits = Edits { list: edits.list.clone(), styles: edits.styles.clone(), ..Default::default() };
        found.text_source = Some(text_edits.apply(svg).into_owned());
    }
    if marked {
        return id_styles::preserve_matches(svg, xml, edits, &mut found.warnings);
    }
    // Only for the texts in what `<use>`s show: keep the sheets if inlining fails or would write a `style`
    // attribute with too many parts. The text import warns when the sheets prevent copying.
    let before = edits.clone();
    let failed = id_styles::preserve_matches(svg, xml, edits, &mut vec![]).is_err();
    if failed || edits.has_too_many_style_parts(before.list.len()) {
        *edits = before;
    }
    Ok(())
}

/// The attributes of the elements that become objects in other applications' namespaces, by the
/// element's id ([`foreign`]).
fn foreign_attributes(svg: &str, xml: &roxmltree::Document, edits: &mut Edits, warnings: &mut Vec<String>) -> HashMap<String, Vec<ForeignAttribute>> {
    let mut found = HashMap::new();
    for e in xml.descendants().filter(|e| e.is_element() && OBJECT_ELEMENTS.contains(&e.tag_name().name())) {
        let kept = foreign(e, warnings);
        if !kept.is_empty() {
            found.insert(edits.id(svg, e), kept);
        }
    }
    found
}

/// The ids of the `<use>` elements that show an image our export wrote once for several objects.
fn shared_images(xml: &roxmltree::Document) -> HashSet<String> {
    let images: HashSet<&str> = xml
        .descendants()
        .filter(|n| n.tag_name().name() == "image" && n.has_attribute(crate::export::SHARED_IMAGE))
        .filter_map(|n| n.attribute("id"))
        .collect();
    let shared = |u: &XNode| u.tag_name().name() == "use" && href(*u).and_then(|h| h.strip_prefix('#')).is_some_and(|h| images.contains(h));
    xml.descendants().filter(shared).filter_map(|u| u.attribute("id")).map(str::to_string).collect()
}

/// The ids of the `<use>` elements that show a text ([`uses_of_texts`](super::text::uses_of_texts)). One
/// without an id gets one where import can find it beside layers: with nothing but unnamed groups,
/// `<switch>`es and `<svg>`s around it.
fn text_uses(svg: &str, xml: &roxmltree::Document, edits: &mut Edits) -> HashSet<String> {
    let id_of = |n: XNode| n.attribute("id").filter(|id| !id.is_empty()).map(str::to_string);
    let wraps = |n: XNode| matches!(n.tag_name().name(), "svg" | "switch") || n.tag_name().name() == "g" && id_of(n).is_none();
    let uses = super::text::uses_of_texts(xml);
    xml.descendants()
        .filter(|n| uses.contains(&n.id()))
        .filter_map(|u| {
            let is_at_top = || u.ancestors().skip(1).filter(XNode::is_element).all(wraps);
            id_of(u).or_else(|| is_at_top().then(|| edits.id(svg, u)))
        })
        .collect()
}

/// The marks our export left on the parts of knockout groups, by the id of the element or, in a
/// symbol, of the mask that stands for its mark ([`mark_in_symbol`]).
fn knockout_marks(svg: &str, xml: &roxmltree::Document, edits: &mut Edits) -> HashMap<String, KnockoutMark> {
    let mut masks = HashMap::new();
    let groups = xml.descendants().filter(|n| n.is_element() && n.tag_name().name() == "g");
    groups
        .filter_map(|g| {
            let mark = KnockoutMark::of(g)?;
            let id = if g.ancestors().any(|a| a.tag_name().name() == "symbol") {
                mark_in_symbol(svg, g, masks.entry(mark), edits)
            } else {
                edits.id(svg, g)
            };
            Some((id, mark))
        })
        .collect()
}

/// Marks `g`, a `<g>` in a `<symbol>`, with a mask, and returns the mask's id. usvg drops the ids of
/// the elements a `<use>` shows, but a group in its tree keeps the id of its mask. Export writes no
/// mask of its own on a marked `<g>`. The groups with the same mark share the mask, which is written
/// for the first of them (`mask`); import never applies it.
fn mark_in_symbol(svg: &str, g: XNode, mask: Entry<'_, KnockoutMark, String>, edits: &mut Edits) -> String {
    let id = mask
        .or_insert_with(|| {
            let id = edits.made_up(g.document());
            if let Some(first) = g.document().root_element().first_child() {
                let def = format!("<mask id=\"{id}\" maskUnits=\"userSpaceOnUse\" width=\"1\" height=\"1\"><rect width=\"1\" height=\"1\"/></mask>");
                edits.insert(first.range().start, def);
            }
            id
        })
        .clone();
    edits.set(svg, g, "mask", &format!("url(#{id})"));
    id
}

/// May the style sheets have an attribute selector, which what is written here may match? A `[` in a CSS comment is
/// none. A `/*` in a `url()` may start no comment, so each `[` counts in a sheet with one.
pub(super) fn has_attribute_selectors(xml: &roxmltree::Document) -> bool {
    let comment_in_url = |text: &str| {
        let text = text.to_ascii_lowercase();
        text.split("url(").skip(1).any(|url| url.split(')').next().is_some_and(|url| url.contains("/*")))
    };
    let sheets = xml.descendants().filter(|n| n.is_element() && n.tag_name().name() == "style").filter_map(|n| n.text());
    sheets.filter(|text| text.contains('[')).any(|text| !text.contains("/*") || css::strip_comments(text).contains('[') || comment_in_url(text))
}

/// Do style rules have to go in the elements' `style` attributes ([`id_styles::preserve_matches`]) for
/// what [`mixing`] writes, `ids` what it gave? With an attribute selector, one may match differently.
/// With an `!important`, one may win over it, in a `style` too: of two, usvg takes the first.
fn rules_reach_marks(xml: &roxmltree::Document, ids: &HashSet<String>) -> bool {
    ids.contains(UNCLIPPED) && rules_reach_styles(xml)
}

/// May a style rule match differently with a declaration added to an element's `style`, or win over it?
fn rules_reach_styles(xml: &roxmltree::Document) -> bool {
    let is_important = |n: XNode| {
        let sheet = n.is_text() && n.parent().is_some_and(|p| p.tag_name().name() == "style");
        sheet && n.text().is_some_and(|css| css.contains("important")) || css::style(n).is_some_and(|css| css.contains("important"))
    };
    has_attribute_selectors(xml) || xml.descendants().any(is_important)
}

/// The id of the clip path that says a group is marked as not isolated, and clips nothing: see [`mixing`].
pub(super) const UNCLIPPED: &str = "vectorcraft-id-unclipped";

/// The declarations of a clip path or mask that marks a group, and of its shape. They win over the rules
/// that match them: usvg leaves out a group whose clip path has nothing to show. One that depends on the
/// size of the viewport, as a `transform-origin` can, gets another id in each viewport of another size.
const OWN_LOOK: &str = "display:inline;visibility:visible;transform:translate(0);transform-origin:0 0;clip-path:none";

/// Where the end tag of the root of `xml` (the text `svg`) starts, and the root's prefix ([`prefix_of`]).
/// `None` for a root without an end tag.
fn end_of_root(svg: &str, xml: &roxmltree::Document) -> Option<(usize, String)> {
    let root = xml.root_element();
    let end = svg.get(..root.range().end)?.rfind("</")?;
    Some((end, prefix_of(svg, root)))
}

/// The namespace prefix of element `n` as `svg` writes it, with its `:`; empty for none.
fn prefix_of(svg: &str, n: XNode) -> String {
    let name = svg.get(n.range().start + 1..tag_name_end(svg, n)).unwrap_or_default();
    name.rsplit_once(':').map(|(prefix, _)| format!("{prefix}:")).unwrap_or_default()
}

/// The ids of the clip paths of the groups export marked as not isolated
/// ([`MIXES`](crate::export::MIXES)). usvg drops the ids of the elements a `<use>` shows, such as a
/// symbol's art, but keeps the clip path of each and its id. A marked group without one is given
/// [`UNCLIPPED`]. (usvg renames one in units of the object's box where it is used again, and one with
/// percentages in another viewport; export writes neither.)
fn mixing(svg: &str, xml: &roxmltree::Document, edits: &mut Edits) -> HashSet<String> {
    let is = |n: &XNode, name: &str| n.is_element() && n.tag_name().name() == name;
    let clip_paths: HashSet<&str> = xml.descendants().filter(|n| is(n, "clipPath")).filter_map(|n| n.attribute("id")).collect();
    let css = css::Styles::new(xml);
    let mut ids = HashSet::new();
    for g in xml.descendants().filter(|g| g.is_element() && g.has_attribute(crate::export::MIXES) && !is(g, "clipPath")) {
        let own = css.own(g, "clip-path").and_then(|v| svgtypes::FuncIRI::from_str(&v).ok().map(|iri| iri.0.to_string()));
        ids.insert(own.filter(|id| clip_paths.contains(id.as_str())).unwrap_or_else(|| {
            edits.style(svg, g, &format!("clip-path:url(#{UNCLIPPED})"));
            UNCLIPPED.to_string()
        }));
    }
    if ids.contains(UNCLIPPED)
        && let Some((end, q)) = end_of_root(svg, xml)
    {
        let path = format!("<{q}path d=\"M0 0h1v1z\" style=\"{OWN_LOOK}\"/>");
        edits.insert(end, format!("<{q}clipPath id=\"{UNCLIPPED}\" style=\"{OWN_LOOK}\">{path}</{q}clipPath>"));
    }
    ids
}

/// [`mixing`] and [`ZeroSize`] in an SVG image, `svg`, which has no prepass of its own: its style sheets keep
/// matching what they matched. The text that takes comes out of `room`, in bytes; `None`, with none left,
/// when [`mixing`] needs more. When [`ZeroSize`] does, the sheets stay, with a warning about what that can
/// change. There is room for `depth` more elements around those that nest the deepest, up to `limit`
/// elements.
pub(super) fn mixing_in_image(
    svg: &str,
    xml: &roxmltree::Document,
    depth: usize,
    limit: usize,
    edits: &mut Edits,
    room: &mut usize,
    warnings: &mut Vec<String>,
) -> Option<HashSet<String>> {
    let ids = if svg.contains(crate::export::MIXES) { mixing(svg, xml, edits) } else { HashSet::new() };
    let moves_rules = ZeroSize::find(xml).leave_out(svg, xml, &HashSet::new(), Room { depth, limit, styles: *room }, edits, warnings);
    if moves_rules || rules_reach_marks(xml, &ids) {
        id_styles::preserve_within(svg, xml, edits, &mut vec![], room).ok()?;
    }
    Some(ids)
}

/// Is there a `transform` CSS declaration in `markers` (`transform` followed by `:`)?
fn has_css_transform(markers: &str) -> bool {
    markers.match_indices("transform").any(|(i, t)| markers.get(i + t.len()..).is_some_and(|s| s.trim_start().starts_with(':')))
}

/// usvg's style sheets drop rules with a `:not()` or `:root` selector (#1557). The properties such rules set
/// on an element go in its `style` attribute, with the value that wins the cascade there (which
/// can be another rule's or the attribute's own), so usvg reads what CSS would. Those in
/// [`Edits::replaced`] have theirs already. A shared style keeps a copy visible where the rule does
/// not hide it. The declarations take their bytes from `room`: `None`, with none left, when there
/// are too few.
fn not_rules(svg: &str, xml: &roxmltree::Document, css: &css::Styles, edits: &mut Edits, room: &mut usize) -> Option<()> {
    let root_start = xml.root_element().range().start;
    let mut displayed = None;
    for n in xml.descendants().filter(XNode::is_element) {
        let mut declarations = String::new();
        for (name, value) in css.set_by_not_rules(n) {
            if edits.replaced.contains(&(n.id(), name.as_str())) {
                continue;
            }
            let value = match name.as_str() {
                "transform" => css_transform::to_svg(&value).unwrap_or(value),
                "font-size" if value.eq_ignore_ascii_case("inherit") => css::INHERITED_FONT_SIZE.into(),
                _ => value,
            };
            let decl = crate::xml_escape(&format!("{name}:{value}"));
            let left = room.checked_sub(decl.len());
            *room = left.unwrap_or_default();
            left?;
            let start = n.range().start;
            let hides_visible_copy = name == "display"
                && value == "none"
                && start < root_start
                && displayed
                    .get_or_insert_with(|| displayed_entities(xml, css, |n| css.own(n, "display").as_deref() == Some("none")))
                    .contains(&start);
            if !hides_visible_copy {
                edits.style(svg, n, &decl);
            }
            declarations.push_str(&decl);
            declarations.push(';');
        }
        edits.compare(n, ":not()", &declarations);
    }
    Some(())
}

/// `svg` (its XML `xml`) with what its style sheets set in `style` attributes instead, so that attributes
/// written later don't change what the selectors match. The text that takes comes out of `room`, in
/// bytes; `None`, with none left, when it is more, and `None` when the sheets set something else on elements
/// that one entity makes. With it, the bytes written again for elements an entity repeats
/// ([`Edits::apply_counting`]).
pub(super) fn without_sheets(svg: &str, xml: &roxmltree::Document, warnings: &mut Vec<String>, room: &mut usize) -> Option<(String, usize)> {
    let mut edits = Edits::default();
    not_rules(svg, xml, &css::Styles::new(xml), &mut edits, room)?;
    id_styles::preserve_within(svg, xml, &mut edits, warnings, room).ok()?;
    if edits.differs {
        return None;
    }
    let (text, repeated) = edits.apply_counting(svg);
    Some((text.into_owned(), repeated))
}

/// The elements that are objects (what [`hidden_objects`] shows).
const OBJECTS: &[&str] = &["g", "a", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "image", "text", "flowRoot", "use"];

/// Is `n` one of the elements that hold objects?
fn is_holder(n: XNode) -> bool {
    is_drawn(n) && matches!(n.tag_name().name(), "g" | "a" | "svg" | "switch")
}

/// Is `n` in a namespace whose elements usvg draws?
fn is_drawn(n: XNode) -> bool {
    matches!(n.tag_name().namespace(), None | Some(SVG_NS))
}

/// Is `n` in an element that only defines something, when neither that element nor one inside it around `n` is
/// one of the elements `linked`?
fn is_unused_definition(n: XNode, linked: &HashSet<roxmltree::NodeId>) -> bool {
    for ancestor in n.ancestors() {
        if linked.contains(&ancestor.id()) {
            return false;
        }
        if only_defines(ancestor) {
            return true;
        }
    }
    false
}

/// Is `n` an element whose content is drawn only where something links to it?
fn only_defines(n: XNode) -> bool {
    matches!(n.tag_name().name(), "defs" | "symbol" | "clipPath" | "mask" | "marker" | "pattern")
}

/// The elements that what may be drawn links to: those with `sheet_ids`, the ids that the style sheets name, and those
/// that an element names which is in no definition or in one that such a link leads to. An `<a>` draws nothing of its
/// target. As usvg reads links, by an `id` or an `xml:id`, a `<use>` or `<tref>` finds the first element with the id
/// ([`first_ids`]), and any other link the last one that usvg keeps ([`depth::by_id`]). The art in a
/// pattern, mask, clip path or marker inherits from the elements around it, so what those pass on ([`inherited_ids`])
/// counts too, also where the art sets its own. What a `<use>` shows inherits from the `<use>`.
fn linked_elements(xml: &roxmltree::Document, sheet_ids: &[String]) -> HashSet<roxmltree::NodeId> {
    let (kept, copied) = (depth::by_id(xml), first_ids(xml));
    let (mut linked, mut seen, mut around) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut todo = vec![xml.root_element()];
    // What is linked to in another way than by a `<use>`.
    let mut resources: Vec<XNode> = sheet_ids.iter().filter_map(|id| kept.get(id.as_str()).copied()).collect();
    loop {
        while let Some(resource) = resources.pop() {
            linked.insert(resource.id());
            todo.push(resource);
            if only_defines(resource) {
                let outer = resource.ancestors().skip(1).take_while(|a| around.insert(a.id()));
                resources.extend(outer.flat_map(inherited_ids).filter_map(|id| kept.get(id.as_str()).copied()));
            }
        }
        let Some(n) = todo.pop() else { break };
        if !seen.insert(n.id()) {
            continue;
        }
        todo.extend(n.children().filter(|c| c.is_element() && !only_defines(*c)));
        let link = href(n).and_then(|h| h.trim().strip_prefix('#'));
        match n.tag_name().name() {
            "a" => {}
            "use" | "tref" => {
                if let Some(shown) = link.and_then(|id| copied.get(id)) {
                    linked.insert(shown.id());
                    todo.push(*shown);
                }
            }
            _ => resources.extend(link.and_then(|id| kept.get(id))),
        }
        resources.extend(n.attributes().flat_map(|a| depth::urls(a.value())).filter_map(|id| kept.get(id)));
    }
    linked
}

/// The ids that the inherited properties of `n` name, in its attributes and its `style`.
fn inherited_ids(n: XNode) -> Vec<String> {
    let style = css::parse_decls(css::style(n).unwrap_or_default());
    let declared = style.iter().map(|(name, value, _)| (name.as_str(), value.as_str()));
    let given = declared.chain(n.attributes().map(|a| (a.name(), a.value())));
    given.filter(|(name, _)| is_inherited(name)).flat_map(|(_, value)| depth::urls(value)).map(str::to_owned).collect()
}

/// The IDs named by local `href` fragments.
fn href_ids<'a>(xml: &'a roxmltree::Document) -> HashSet<&'a str> {
    xml.descendants().filter_map(href).filter_map(|h| h.trim().strip_prefix('#')).collect()
}

/// The IDs named by URLs in stylesheet declarations.
fn stylesheet_url_ids(css: &css::Styles) -> impl Iterator<Item = String> {
    let ids = |decls: &[(String, String, bool)]| decls.iter().flat_map(|(_, value, _)| depth::urls(value)).map(str::to_owned).collect::<Vec<_>>();
    let (supported, unsupported) = css.of_rules(ids);
    supported.into_iter().chain(unsupported).flatten()
}

/// The source positions of entity elements displayed in at least one place. Definitions count when what may be drawn
/// links to them or to a group around them ([`linked_elements`]). An element in a hidden one is not displayed, unless
/// such a link names it or one between the two.
fn displayed_entities<'a, 'input>(
    xml: &'a roxmltree::Document<'input>,
    css: &css::Styles,
    mut is_hidden: impl FnMut(XNode<'a, 'input>) -> bool,
) -> HashSet<usize> {
    let root = xml.root_element();
    let in_entity = |n: XNode| n.is_element() && n.range().start < root.range().start;
    if !root.descendants().any(in_entity) {
        return HashSet::new();
    }
    let sheet_ids: Vec<String> = stylesheet_url_ids(css).collect();
    let referenced = linked_elements(xml, &sheet_ids);
    let (mut hidden, mut displayed) = (HashSet::new(), HashSet::new());
    // A parent comes before its children.
    for n in root.descendants().filter(XNode::is_element) {
        let in_hidden = !referenced.contains(&n.id()) && n.parent().is_some_and(|parent| hidden.contains(&parent.id()));
        if in_hidden || is_hidden(n) {
            hidden.insert(n.id());
        } else if in_entity(n) && !is_unused_definition(n, &referenced) {
            displayed.insert(n.range().start);
        }
    }
    displayed
}

/// What [`hidden_objects`] did.
#[derive(Default)]
struct Hidden<'a, 'input> {
    /// How many of the `<g>`s it wrote are in one another.
    depth: usize,
    /// The elements it put in a `<g>` each.
    wrapped: HashSet<roxmltree::NodeId>,
    /// The undisplayed objects that stay as they are because an entity displays them in another place.
    shown_elsewhere: Vec<XNode<'a, 'input>>,
}

/// Show the undisplayed objects outside `<defs>` (and the like) for usvg, recording their ids. The
/// objects in a `<switch>` count too (some apps wrap all their layers in one), and so do those in a
/// nested `<svg>`. An undisplayed `<svg>` or `<switch>` with objects in it is put in a hidden `<g>`
/// ([`Showing::wrap`]): at most `room` in one another, which is how much deeper the elements may nest.
/// What is in the `<svg>`s `empty` stays as it is: they show nothing.
fn hidden_objects<'a, 'input>(
    svg: &str,
    xml: &'a roxmltree::Document<'input>,
    css: &css::Styles,
    empty: &HashSet<roxmltree::NodeId>,
    edits: &mut Edits,
    found: &mut Found,
    room: usize,
) -> Hidden<'a, 'input> {
    let linked = href_ids(xml);
    let root = xml.root_element();
    let texts = (!css.has_not_rules() && css.of_rules(sets_hidden_properties).1.contains(&true)).then(|| id_styles::style_texts(xml));
    let resolver = texts.as_deref().and_then(|texts| id_styles::Resolver::new(xml, texts));
    let mut showing = Showing::new(svg, xml, css, resolver);
    let displayed = displayed_entities(xml, css, |n| showing.is_hidden(n));
    let mut shown_elsewhere = vec![];
    // With each element, the room left for the `<g>`s in it, and whether it is in a nested `<svg>`.
    let mut todo: Vec<(XNode, usize, bool)> = root.children().filter(XNode::is_element).map(|n| (n, room, false)).collect();
    let mut least = room;
    while let Some((n, mut room, nested)) = todo.pop() {
        let tag = n.tag_name().name();
        if !is_drawn(n) || empty.contains(&n.id()) || n.attribute("id").is_some_and(|id| linked.contains(id)) {
            continue;
        }
        // In an entity's value, where an element is written once for every place that shows it.
        let in_entity = n.range().start < root.range().start;
        if in_entity && (nested || tag == "svg") {
            continue;
        }
        if matches!(tag, "svg" | "switch") && showing.is_hidden(n) {
            if in_entity {
                continue;
            }
            let Some(inner) = showing.wrap(n, room, edits, found) else { continue };
            room = inner;
            least = least.min(room);
        }
        if is_holder(n) {
            todo.extend(n.children().filter(XNode::is_element).map(|c| (c, room, nested || tag == "svg")));
        }
        if !OBJECTS.contains(&tag) || !showing.is_hidden(n) {
            continue;
        }
        if in_entity && displayed.contains(&n.range().start) {
            shown_elsewhere.push(n);
        } else if showing.show(n, edits, found) {
            found.hidden.insert(edits.id(svg, n));
        }
    }
    if showing.too_deep {
        found.warnings.push("hidden art was left out: it is nested too deeply".into());
    }
    if showing.too_long {
        found.warnings.push("hidden art was left out: the styles it inherits are too long".into());
        // The files the SVG links to are read after this, and can make room.
        crate::chunks::note_short(MAX_INHERITED as u64, showing.most_inherited as u64);
    }
    if showing.unstyled {
        found.warnings.push("hidden art was left out: the style sheet can't be kept when it is shown".into());
    }
    // The ends first: that of an element can be where the next one starts.
    let wraps = showing.wraps;
    let wrapped = wraps.iter().map(|w| w.node).collect();
    edits.id_edits.extend(wraps.iter().map(|w| (w.range.end..w.range.end, w.close.clone())));
    edits.id_edits.extend(wraps.into_iter().map(|w| (w.range.start..w.range.start, w.open)));
    Hidden { depth: room.saturating_sub(least), wrapped, shown_elsewhere }
}

/// How [`hidden_objects`] shows undisplayed elements.
struct Showing<'a> {
    svg: &'a str,
    css: &'a css::Styles,
    resolver: Option<id_styles::Resolver<'a>>,
    /// For each rule, does it set `display` with `!important`?
    important: Vec<bool>,
    /// Does a rule do so whose selector the cascade doesn't support, and which may match any element?
    unread_important: bool,
    /// The properties to resolve for a wrapper. Without a resolver, omit those set by unsupported selectors.
    inherited: Vec<&'static str>,
    /// The bytes for the values that [`Showing::values_inherited`] finds ([`inherited_room`]), and those left.
    most_inherited: usize,
    inherited_room: usize,
    has_sheet: bool,
    /// Can the rules go in the elements' `style` attributes? Found out once something needs it.
    can_move_rules: Option<bool>,
    /// The [`drawing_holders`], found once something needs them.
    drawing: Option<HashSet<roxmltree::NodeId>>,
    wraps: Vec<Wrap>,
    /// Was something left out that would nest too deeply?
    too_deep: bool,
    /// Was something left out as what it inherits is past [`MAX_INHERITED`]?
    too_long: bool,
    /// Was something left out as the rules can't move?
    unstyled: bool,
}

impl<'a> Showing<'a> {
    fn new(svg: &'a str, xml: &roxmltree::Document, css: &'a css::Styles, resolver: Option<id_styles::Resolver<'a>>) -> Self {
        let has_text = |n: XNode| n.children().filter(XNode::is_text).any(|t| t.text().is_some_and(|t| !t.trim().is_empty()));
        let has_sheet = xml.descendants().any(|n| n.tag_name().name() == "style" && has_text(n));
        let (important, unread) = css.of_rules(sets_display_important);
        let is_read =
            |name: &&str| resolver.is_some() || !css.of_rules(|declarations| declarations.iter().any(|(k, _, _)| k == name)).1.contains(&true);
        let inherited = INHERITED.iter().copied().filter(is_read).collect();
        let most_inherited = inherited_room();
        Self {
            svg,
            css,
            resolver,
            important,
            unread_important: unread.contains(&true),
            inherited,
            most_inherited,
            inherited_room: most_inherited,
            has_sheet,
            can_move_rules: None,
            drawing: None,
            wraps: vec![],
            too_deep: false,
            too_long: false,
            unstyled: false,
        }
    }

    fn is_hidden(&mut self, n: XNode<'a, '_>) -> bool {
        own_for_showing(self.css, self.resolver.as_mut(), n, "display").as_deref() == Some("none")
    }

    fn can_move_rules(&mut self, xml: &roxmltree::Document) -> bool {
        let (svg, has_sheet) = (self.svg, self.has_sheet);
        *self.can_move_rules.get_or_insert_with(|| !has_sheet || id_styles::can_preserve(svg, xml))
    }

    /// Shows element `n` with a `style` declaration. An important display declaration needs the rules to move
    /// so [`id_styles::preserve_matches`] can leave it out. Leave the element out if the rules cannot move.
    fn show(&mut self, n: XNode<'a, '_>, edits: &mut Edits, found: &mut Found) -> bool {
        let resolved_important = self.resolver.as_mut().and_then(|r| r.own(n, "display")).is_some_and(|value| value.important);
        let is_important = resolved_important
            || css::style(n).is_some_and(|s| sets_display_important(&css::parse_decls(s)))
            || self.css.matches_any(n, |rule| self.important.get(rule) == Some(&true));
        if is_important && !self.can_move_rules(n.document()) {
            self.unstyled = true;
            return false;
        }
        let is_important = is_important || self.unread_important && self.can_move_rules(n.document());
        found.moves_rules |= is_important;
        edits.style(self.svg, n, if is_important { "display:inline!important" } else { SHOWN });
        true
    }

    /// Shows the nested `<svg>` or `<switch>` `n` in a hidden `<g>` ([`Wrap`]), as usvg keeps no id for a
    /// `<switch>`, nor for a nested `<svg>` that doesn't clip. The part of `room` left for those in it, or
    /// `None` where it is left out. The rules move, as the `<g>` would change what they match.
    fn wrap(&mut self, n: XNode<'a, '_>, room: usize, edits: &mut Edits, found: &mut Found) -> Option<usize> {
        if !self.drawing.get_or_insert_with(|| drawing_holders(n.document())).contains(&n.id()) {
            return None;
        }
        let Some(inner) = room.checked_sub(1) else {
            self.too_deep = true;
            return None;
        };
        if !self.can_move_rules(n.document()) {
            self.unstyled = true;
            return None;
        }
        let Some(values) = self.values_inherited(n) else {
            self.too_long = true;
            return None;
        };
        let wrap = Wrap::of(self.svg, n, edits)?;
        if !self.show(n, edits, found) {
            return None;
        }
        self.inherit(n, values, edits, found);
        found.moves_rules |= self.has_sheet;
        found.hidden.insert(wrap.id.clone());
        found.hidden_wraps.insert(wrap.id.clone());
        self.wraps.push(wrap);
        Some(inner)
    }

    /// The values of the [`INHERITED`] properties that element `n` takes from its parent by `inherit`,
    /// XML-escaped. `None`, with no room left, when they are too long.
    fn values_inherited(&mut self, n: XNode<'a, '_>) -> Option<Vec<(&'static str, String)>> {
        let is_inherit = |value: &Option<Cow<'_, str>>| value.as_deref() == Some("inherit");
        let mut own = |node: XNode<'a, '_>, name: &str| own_for_showing(self.css, self.resolver.as_mut(), node, name);
        let mut values = vec![];
        for name in &self.inherited {
            if !is_inherit(&own(n, name)) {
                continue;
            }
            if self.inherited_room == 0 {
                return None;
            }
            let mut set = n.ancestors().skip(1).filter(XNode::is_element).map(|a| own(a, name));
            if let Some(value) = set.find(|value| !is_inherit(value)).flatten() {
                // Escaping only makes a value longer: one too long already isn't escaped.
                let escaped = (value.len() <= self.inherited_room).then(|| crate::xml_escape(&value));
                let fitting = escaped.and_then(|value| Some((self.inherited_room.checked_sub(value.len())?, value)));
                let Some((left, value)) = fitting else {
                    self.inherited_room = 0;
                    return None;
                };
                self.inherited_room = left;
                values.push((*name, value));
            }
        }
        Some(values)
    }

    /// Sets the properties of element `n` to `values` ([`Showing::values_inherited`]), which the `<g>` around
    /// it doesn't have. An `inherit` in its `style` that is `!important` has to be left out for them, as
    /// [`id_styles::preserve_matches`] does. They aren't `!important` themselves: usvg passes that on to what
    /// inherits them.
    fn inherit(&self, n: XNode, values: Vec<(&'static str, String)>, edits: &mut Edits, found: &mut Found) {
        for (name, value) in values {
            found.moves_rules |= css::style(n).is_some_and(|s| css::parse_decls(s).iter().any(|(k, _, important)| *important && k == name));
            edits.replaced.insert((n.id(), name));
            edits.style(self.svg, n, &format!("{name}:{value}"));
        }
    }
}

fn own_for_showing<'a>(css: &css::Styles, resolver: Option<&mut id_styles::Resolver<'a>>, n: XNode<'a, '_>, name: &str) -> Option<Cow<'a, str>> {
    match resolver {
        Some(resolver) => resolver.own(n, name).map(|value| Cow::Borrowed(value.text)),
        None => css.own(n, name).map(Cow::Owned),
    }
}

/// The properties that an element takes from its parent only by `inherit`, and that an `<svg>` or a `<switch>`
/// is drawn with.
const INHERITED: &[&str] = &["clip-path", "filter", "mask", "opacity", "overflow"];

/// The most bytes of values, XML-escaped, written for the [`INHERITED`] properties of all elements, for each
/// chunk of the drawing being imported (the file is untrusted).
const MAX_INHERITED: usize = 1 << 20;

/// The most bytes of those values in the drawing being imported: past [`MAX_INHERITED`], as many as the free
/// memory has room for.
pub(super) fn inherited_room() -> usize {
    usize::try_from(crate::chunks::writable(MAX_INHERITED as u64)).unwrap_or(usize::MAX)
}

/// The declaration that shows an undisplayed element.
const SHOWN: &str = "display:inline";

/// Do these declarations set `display` with `!important`?
fn sets_display_important(declarations: &[(String, String, bool)]) -> bool {
    declarations.iter().any(|(name, _, important)| *important && name == "display")
}

/// Do these declarations affect whether an object is hidden or what a wrapper has to preserve?
fn sets_hidden_properties(declarations: &[(String, String, bool)]) -> bool {
    declarations.iter().any(|(name, _, _)| name == "display" || INHERITED.contains(&name.as_str()))
}

/// The elements that hold objects other than groups, themselves or in the holders in them.
fn drawing_holders(xml: &roxmltree::Document) -> HashSet<roxmltree::NodeId> {
    let mut found = HashSet::new();
    for n in xml.descendants().filter(|n| n.is_element() && is_drawn(*n) && !is_holder(*n) && OBJECTS.contains(&n.tag_name().name())) {
        for holder in n.ancestors().skip(1) {
            if !is_holder(holder) || !found.insert(holder.id()) {
                break;
            }
        }
    }
    found
}

/// The `<g>` that [`Showing::wrap`] puts an element in.
struct Wrap {
    id: String,
    /// The element.
    node: roxmltree::NodeId,
    /// Where the element is.
    range: std::ops::Range<usize>,
    open: String,
    close: String,
}

impl Wrap {
    /// The `<g>` for element `n` of `svg`, with a made-up id. It has the conditions of `n`, which a
    /// `<switch>` around it chooses by. `None` where the text has no tag to take the namespace from.
    fn of(svg: &str, n: XNode, edits: &mut Edits) -> Option<Self> {
        let q = super::text::qualifier(svg, n.parent_element()?)?;
        let id = edits.made_up(n.document());
        let mut open = format!("<{q}g id=\"{id}\"");
        for name in ["requiredExtensions", "requiredFeatures", "systemLanguage"] {
            if let Some(value) = n.attribute(name) {
                open.push_str(&format!(" {name}=\"{}\"", crate::xml_escape(value)));
            }
        }
        open.push('>');
        Some(Self { id, node: n.id(), range: n.range(), open, close: format!("</{q}g>") })
    }
}

/// Do style rules have to go in the elements' `style` attributes ([`id_styles::preserve_matches`]), so
/// that the ids, lengths and elements written here change nothing about what the selectors match?
fn rules_must_move(xml: &roxmltree::Document, attribute_selectors: bool, edits: &Edits, found: &Found) -> bool {
    found.moves_rules || attribute_selectors && !edits.ids.is_empty() || rules_reach_marks(xml, &found.mixing)
}

/// Where the start tag of element `n` ends its name (where an attribute can go).
pub(super) fn tag_name_end(svg: &str, n: XNode) -> usize {
    let start = n.range().start;
    svg.get(start + 1..).and_then(|s| s.find(|c: char| c.is_whitespace() || c == '/' || c == '>')).map_or(start + 2, |i| start + 1 + i)
}

/// What import keeps of an element's own attributes: its `data-*` attributes and CSS classes.
pub(super) type Extras = (Vec<(String, String)>, Vec<String>);

/// The CSS classes of element `e`, in order and without repeats. Classes our own export
/// generated are identified by the prefix and count recorded on the exported root. A class list
/// is split on SVG's five ASCII whitespace characters only, so a no-break space stays inside a name.
fn user_classes(e: XNode, generated: Option<(&str, usize)>) -> Vec<String> {
    let generated = |c: &str| {
        generated.is_some_and(|(prefix, count)| {
            c.rsplit_once('-').is_some_and(|(base, number)| {
                base == prefix
                    && number.as_bytes().first().is_some_and(|byte| matches!(*byte, b'1'..=b'9'))
                    && number.bytes().all(|byte| byte.is_ascii_digit())
                    && number.parse::<usize>().is_ok_and(|index| index <= count)
            })
        })
    };
    let mut out: Vec<String> = Vec::new();
    for c in e.attribute("class").into_iter().flat_map(|v| v.split(['\u{20}', '\t', '\n', '\u{c}', '\r']).filter(|c| !c.is_empty())) {
        if out.len() < crate::source::MAX_CLASSES && !generated(c) && !out.iter().any(|k| k == c) {
            out.push(c.to_string());
        }
    }
    out
}

/// The elements that become objects, whose `data-*` attributes, classes and other applications'
/// attributes are kept.
const OBJECT_ELEMENTS: &[&str] = &["g", "a", "use", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "image", "text"];

/// The most `data-*` attributes kept per element (the file is untrusted).
const MAX_DATA: usize = 64;

/// The `data-*` attributes of element `e`, in order, without the `data-` (ours, `data-name` and
/// `data-vc-*`, aside).
fn user_data(e: XNode) -> Vec<(String, String)> {
    e.attributes()
        .filter(|a| a.namespace().is_none())
        .filter_map(|a| Some((a.name().strip_prefix("data-")?, a.value())))
        .filter(|(k, _)| !k.is_empty() && *k != "name" && !k.starts_with("vc-"))
        .take(MAX_DATA)
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// The namespaces whose attributes VectorCraft reads, writes or makes again itself: their
/// attributes aren't kept as another application's ([`foreign`]).
const OWN_NAMESPACES: &[&str] = &[
    "http://www.w3.org/2000/svg",
    "http://www.w3.org/1999/xlink",
    "http://www.w3.org/XML/1998/namespace",
    "http://www.w3.org/2000/xmlns/",
    INKSCAPE,
    "http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd",
    crate::EDITING_NS,
];

/// The most attributes in other applications' namespaces kept per element (the file is untrusted).
pub const MAX_FOREIGN: usize = 64;

/// The longest value of such an attribute kept, in bytes; a longer one is left out.
pub const MAX_FOREIGN_VALUE: usize = 64 * 1024;

/// The namespace of attribute `a` when it is another application's ([`OWN_NAMESPACES`] aside).
fn foreign_ns<'a>(a: &roxmltree::Attribute<'a, '_>) -> Option<&'a str> {
    a.namespace().filter(|ns| !OWN_NAMESPACES.contains(ns))
}

/// Does any element of `xml` have an attribute in another application's namespace? Most files
/// declare only namespaces VectorCraft reads itself (XLink), and skip the scan for them.
fn has_foreign_attributes(xml: &roxmltree::Document) -> bool {
    xml.descendants().filter(XNode::is_element).any(|e| e.attributes().any(|a| foreign_ns(&a).is_some()))
}

/// The attributes of element `e` in other applications' namespaces, in order, with the prefix the
/// file gives each namespace: `plotter:pen="2"`. Those past [`MAX_FOREIGN`], and values longer
/// than [`MAX_FOREIGN_VALUE`], are left out with a warning.
fn foreign(e: XNode, warnings: &mut Vec<String>) -> Vec<ForeignAttribute> {
    let mut kept = vec![];
    let mut left_out = false;
    for a in e.attributes() {
        let Some(ns) = foreign_ns(&a) else { continue };
        if kept.len() == MAX_FOREIGN || a.value().len() > MAX_FOREIGN_VALUE {
            left_out = true;
            continue;
        }
        // A namespaced attribute always has a prefix in the file; `ns` stands in where the only
        // one found is the default namespace's (export makes it unique).
        let prefix = e.lookup_prefix(ns).filter(|p| !p.is_empty()).unwrap_or("ns");
        kept.push(ForeignAttribute { ns: ns.to_string(), prefix: prefix.to_string(), name: a.name().to_string(), value: a.value().to_string() });
    }
    if left_out {
        let w = format!(
            "other applications' attributes past {MAX_FOREIGN} on an element, or longer than {} KiB, were left out",
            MAX_FOREIGN_VALUE / 1024
        );
        if !warnings.contains(&w) {
            warnings.push(w);
        }
    }
    kept
}

/// The elements whose event attributes are kept: the objects, and type.
const EVENT_ELEMENTS: &[&str] = &["g", "a", "use", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "image", "text"];

/// The event attributes of element `e` that the SVG Interactivity panel lists ([`SVG_EVENTS`]),
/// in order: the JavaScript is kept as text and never run.
fn user_events(e: XNode) -> Vec<(String, String)> {
    e.attributes()
        .filter(|a| a.namespace().is_none() && SVG_EVENTS.contains(&a.name()))
        .map(|a| (a.name().to_string(), a.value().to_string()))
        .collect()
}

/// The JavaScript files the `<script>` elements link to, in order and each once, at most
/// [`MAX_SVG_SCRIPTS`] (the file is untrusted): the links are kept as text, and the files are never
/// read or run. Inline scripts and the links past the limit are left out with a warning.
fn linked_scripts(xml: &roxmltree::Document, warnings: &mut Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut over = false;
    for s in xml.descendants().filter(|n| n.is_element() && n.tag_name().name() == "script") {
        match href(s) {
            Some(h) if out.iter().any(|o| o == h) => {}
            Some(h) if out.len() < MAX_SVG_SCRIPTS => out.push(h.to_string()),
            Some(_) => over = true,
            None if s.text().is_some_and(|t| !t.trim().is_empty()) => {
                let w = "inline scripts were left out: only linked JavaScript files are kept".to_string();
                if !warnings.contains(&w) {
                    warnings.push(w);
                }
            }
            None => {}
        }
    }
    if over {
        warnings.push(format!("more than {MAX_SVG_SCRIPTS} JavaScript files are linked: only the first {MAX_SVG_SCRIPTS} were kept"));
    }
    out
}

/// Make `n` link to `url`, unless it links somewhere already (an inner link wins).
pub(super) fn link(n: &mut Node, url: &str) {
    if n.url().is_none() {
        n.edit_attrs(|a| a.url = url.to_string());
    }
}

pub(super) struct Label {
    pub(super) name: String,
    pub(super) from_data_name: bool,
    pub(super) explicit_id: bool,
    /// This id ends in an export collision suffix and its unsuffixed id also exists.
    pub(super) has_unsuffixed_id: bool,
}

/// The names apps keep beside element ids, by id: `data-name`, `inkscape:label`, `serif:id` or
/// `aria-label` (the first one present).
pub(super) fn labels(xml: &roxmltree::Document) -> HashMap<String, Label> {
    const SERIF: &str = "http://www.serif.com/";
    let ids: HashSet<&str> = xml.descendants().filter_map(|n| n.attribute("id")).collect();
    xml.descendants()
        .filter_map(|n| {
            let id = n.attribute("id").filter(|id| !id.is_empty())?;
            let data_name = n.attribute("data-name");
            let explicit_id = n.attribute(crate::EXPLICIT_ID) == Some("true");
            let name = data_name
                .or_else(|| n.attribute((INKSCAPE, "label")))
                .or_else(|| n.attribute((SERIF, "id")))
                .or_else(|| n.attribute("aria-label"))
                .or(explicit_id.then_some(id))?;
            let has_unsuffixed_id = id.rsplit_once('-').is_some_and(|(stem, suffix)| {
                matches!(suffix.as_bytes(), [b'2'..=b'9'] | [b'1'..=b'9', _, ..]) && suffix.bytes().all(|b| b.is_ascii_digit()) && ids.contains(stem)
            });
            Some((id.to_string(), Label { name: name.to_string(), from_data_name: data_name.is_some(), explicit_id, has_unsuffixed_id }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that already holds the made-up ids does not make each new id try them all again:
    /// 5,000 ids made up past 50,000 taken ones try 55,000 numbers, not 250 million.
    #[test]
    fn made_up_ids_skip_the_taken_ones_once() {
        let taken: String = (0..50_000).map(|i| format!("<g id=\"{MADE_UP_ID}{i}\"/>")).collect();
        let bare = "<rect/>".repeat(5_000);
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\">{taken}{bare}</svg>");
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let rects: Vec<XNode> = doc.descendants().filter(|n| n.has_tag_name("rect")).collect();
        let mut edits = Edits::default();
        TRIED.set(0);
        let ids: Vec<String> = rects.iter().map(|n| edits.id(&svg, *n)).collect();
        assert_eq!(TRIED.get(), 55_000);
        assert_eq!(ids.first().map(String::as_str), Some(format!("{MADE_UP_ID}50000").as_str()));
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
    }

    /// The elements an entity repeats are one in the text: what is added to each of them is written once, in
    /// quotes that don't end the entity's value. Values that differ are a conflict.
    #[test]
    fn what_repeated_entities_are_given_is_written_once() {
        for (value, quote) in [("\"<rect/>\"", '\''), ("'<rect/>'", '"')] {
            let svg = format!("<!DOCTYPE svg [<!ENTITY r {value}>]><svg xmlns=\"http://www.w3.org/2000/svg\">&r;&r;</svg>");
            let doc = crate::import::parse(&svg).unwrap();
            let rects: Vec<XNode> = doc.descendants().filter(|n| n.has_tag_name("rect")).collect();
            assert_eq!(rects.len(), 2);
            let edited = |widths: [&str; 2]| {
                let mut edits = Edits::default();
                for (n, width) in rects.iter().zip(widths) {
                    assert_eq!(edits.id(&svg, *n), format!("{MADE_UP_ID}0"));
                    edits.set(&svg, *n, "width", width);
                    edits.style(&svg, *n, "fill:red");
                }
                (edits.conflict(), edits.apply(&svg).into_owned())
            };
            let (conflict, text) = edited(["9", "9"]);
            let once = |added: &str| text.matches(&added.replace('"', &quote.to_string())).count();
            let id = format!(" id=\"{MADE_UP_ID}0\"");
            let counts = [id.as_str(), " width=\"9\"", " style=\"fill:red\""].map(once);
            assert_eq!((conflict, counts), (false, [1; 3]), "{text}");
            assert!(crate::import::parse(&text).is_ok(), "{text}");
            assert!(edited(["9", "8"]).0, "{value}");
        }
    }
}
