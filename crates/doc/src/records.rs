use super::{Affine, Arc, Deserialize, Node, NodeId, Point, Serialize};

/// New art on a locked artboard ([`Document::new_art`]). Setting it changes the document in
/// place, so a selection change that sets it doesn't replace the document.
#[derive(Default)]
pub struct NewArtIds(pub(crate) std::sync::RwLock<Arc<std::collections::HashSet<NodeId>>>);

impl NewArtIds {
    /// The objects.
    pub fn get(&self) -> Arc<std::collections::HashSet<NodeId>> {
        self.0.read().map(|g| g.clone()).unwrap_or_default()
    }
    /// Make `ids` the objects.
    pub fn set(&self, ids: Arc<std::collections::HashSet<NodeId>>) {
        if let Ok(mut g) = self.0.write() {
            *g = ids;
        }
    }
}

impl Clone for NewArtIds {
    fn clone(&self) -> Self {
        NewArtIds(std::sync::RwLock::new(self.get()))
    }
}

/// Editing state, not document content: two documents are equal whatever new art they name.
impl PartialEq for NewArtIds {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for NewArtIds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("NewArtIds").field(&self.get()).finish()
    }
}

/// When a document's type was last measured as a whole ([`Document::type_measured`]): the value
/// a count of font and Language pack changes had then (the app moves it each time the fonts every
/// document may draw in or the installed packs change), or 0 when not yet. A document whose value
/// is not the count's now has type laid out in other fonts or with other packs. Measuring that
/// finds nothing to change sets it in place ([`TypeMeasured::set`]), so the document, and every
/// copy that shares it (an undo step), stays the same document. A cache key, not document content:
/// two documents are equal whatever it holds.
/// [`Document::plugins_evaluated`] holds a count of plug-in changes the same way.
///
/// [`Document::type_measured`]: crate::Document::type_measured
/// [`Document::plugins_evaluated`]: crate::Document::plugins_evaluated
#[derive(Default)]
pub struct TypeMeasured(std::sync::atomic::AtomicU64);

impl TypeMeasured {
    /// The count's value when the type was last measured; 0: not yet.
    pub fn get(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::Acquire)
    }
    /// The type was measured when the count was `generation`.
    pub fn set(&self, generation: u64) {
        self.0.store(generation, std::sync::atomic::Ordering::Release);
    }
}

impl Clone for TypeMeasured {
    fn clone(&self) -> Self {
        TypeMeasured(std::sync::atomic::AtomicU64::new(self.get()))
    }
}

/// A cache key, not document content.
impl PartialEq for TypeMeasured {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Leaves the count out, as it follows changes anywhere in the process and is not document content.
impl std::fmt::Debug for TypeMeasured {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TypeMeasured")
    }
}

/// Opacity-mask editing mode: `object`'s mask art lives on the temporary `layer` while editing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaskEdit {
    pub object: NodeId,
    pub layer: NodeId,
}

/// Symbol editing mode: the art of symbol `symbol` lives on the temporary `layer` while editing,
/// placed by `xf` (from the symbol's coordinates to the document's), and goes back into the symbol
/// after each edit, so every instance follows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SymbolEdit {
    pub symbol: String,
    pub layer: NodeId,
    /// The instance editing was entered from (a double-click on it), selected again on leaving after an edit;
    /// `None` when it was entered from the Symbols panel.
    pub instance: Option<NodeId>,
    pub xf: Affine,
    /// The symbol's art is a group whose members are on the layer: the group takes them back.
    pub group: bool,
    /// An edit changed the art since editing was entered.
    pub changed: bool,
    /// The isolated object from before editing was entered, isolated again on leaving.
    #[serde(default)]
    pub back_isolation: Option<NodeId>,
    /// The current layer from before editing was entered, current again on leaving.
    #[serde(default)]
    pub back_layer: Option<NodeId>,
}

/// A saved view (View → New View…): zoom, centre and rotation, listed at the bottom of the View menu.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedView {
    pub name: String,
    pub center: Point,
    pub zoom: f64,
    #[serde(default)]
    pub rotation: f64,
}

impl SavedView {
    /// Most views a document keeps (the View menu lists every one).
    pub const MAX: usize = 25;
    /// Longest name, in characters.
    pub const MAX_NAME: usize = 255;

    /// `name` trimmed and cut to [`Self::MAX_NAME`] characters (`None` when blank).
    pub fn clean_name(name: &str) -> Option<String> {
        let name: String = name.trim().chars().take(Self::MAX_NAME).collect();
        (!name.is_empty()).then_some(name)
    }

    /// The first "View N" none of `saved` is named.
    pub fn default_name(saved: &[SavedView]) -> String {
        (1..=saved.len() + 1).map(|i| format!("View {i}")).find(|n| !saved.iter().any(|x| &x.name == n)).unwrap_or_default()
    }

    /// Can the canvas show this view: a finite centre and a finite, positive zoom.
    pub fn is_usable(&self) -> bool {
        self.center.x.is_finite() && self.center.y.is_finite() && self.zoom.is_finite() && self.zoom > 0.0
    }
}

/// A saved selection (Select → Save Selection…): the objects that were selected, listed by name at
/// the bottom of the Select menu.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedSelection {
    pub name: String,
    pub objects: Vec<NodeId>,
}

impl SavedSelection {
    /// Most saved selections a document keeps (the Select menu lists every one).
    pub const MAX: usize = 25;
    /// Longest name, in characters.
    pub const MAX_NAME: usize = 255;

    /// `name` trimmed and cut to [`Self::MAX_NAME`] characters (`None` when blank).
    pub fn clean_name(name: &str) -> Option<String> {
        let name: String = name.trim().chars().take(Self::MAX_NAME).collect();
        (!name.is_empty()).then_some(name)
    }

    /// The first "Selection N" none of `saved` is named.
    pub fn default_name(saved: &[SavedSelection]) -> String {
        (1..=saved.len() + 1).map(|i| format!("Selection {i}")).find(|n| !saved.iter().any(|x| &x.name == n)).unwrap_or_default()
    }
}

/// An SVG filter the document holds (Effect › SVG Filters): a `<filter>` element named by its
/// `id`, listed in the SVG Filters submenu and in Apply SVG Filter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SvgFilter {
    /// The filter element's `id`.
    pub name: String,
    /// The `<filter>` element's XML, as it was written.
    pub xml: String,
}

impl SvgFilter {
    /// Most SVG filters a document holds.
    pub const MAX: usize = 64;
    /// Longest filter element, in bytes, without the data URLs of its pictures.
    pub const MAX_XML: usize = 64 * 1024;
    /// Most bytes the data URLs of one filter's pictures (`<feImage>`) take together.
    pub const MAX_PICTURES: usize = 1024 * 1024;
    /// Longest filter element with its pictures.
    pub const MAX_WITH_PICTURES: usize = Self::MAX_XML + Self::MAX_PICTURES;

    /// The bytes of `xml` that are `href` values of `<feImage>`s starting with `data:`. A URL whose `data:`
    /// is written another way, as with a character reference in it, doesn't count.
    pub fn pictures(xml: &str) -> usize {
        const UNREAD: [(&str, &str); 4] = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>"), ("/", ">")];
        let space = |c| matches!(c, ' ' | '\t' | '\n' | '\r');
        let (mut rest, mut bytes) = (xml, 0);
        while let Some((_, tag)) = rest.split_once('<') {
            if let Some(&(start, end)) = UNREAD.iter().find(|&&(start, _)| tag.starts_with(start)) {
                let Some((_, after)) = tag.strip_prefix(start).and_then(|body| body.split_once(end)) else { break };
                rest = after;
                continue;
            }
            let Some(end) = tag.find(|c| space(c) || matches!(c, '/' | '>' | '<')) else { break };
            let Some((name, attrs)) = tag.split_at_checked(end) else { break };
            if name.is_empty() || name.starts_with('!') {
                break;
            }
            let is_image = Self::names(name, "feImage");
            let mut attrs = attrs;
            loop {
                let next = attrs.trim_start_matches(space);
                if let Some(after) = next.strip_prefix("/>").or_else(|| next.strip_prefix('>')) {
                    rest = after;
                    break;
                }
                let Some(end) = next.find(|c| space(c) || matches!(c, '=' | '/' | '>' | '<' | '"' | '\'')) else { return bytes };
                let Some((name, eq)) = next.split_at_checked(end) else { return bytes };
                if name.is_empty() || next.len() == attrs.len() {
                    return bytes;
                }
                let Some(value) = eq.trim_start_matches(space).strip_prefix('=').map(|v| v.trim_start_matches(space)) else { return bytes };
                let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\'')) else { return bytes };
                let Some((value, after)) = value.strip_prefix(quote).and_then(|v| v.split_once(quote)) else { return bytes };
                if is_image && Self::names(name, "href") && Self::is_data_url(value) {
                    bytes += value.len();
                }
                attrs = after;
            }
        }
        bytes
    }

    fn names(qualified: &str, local: &str) -> bool {
        qualified == local || qualified.split_once(':').is_some_and(|(prefix, name)| !prefix.is_empty() && name == local)
    }

    /// Does the `href` value `value` start with `data:`, as it is written?
    pub fn is_data_url(value: &str) -> bool {
        value.trim_start().get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
    }

    /// Is a filter with `length` bytes beside its pictures and `pictures` bytes of them within the limits?
    pub const fn fits(length: usize, pictures: usize) -> bool {
        length <= Self::MAX_XML && pictures <= Self::MAX_PICTURES
    }

    /// Is filter `xml` within the limits ([`Self::fits`])? Told by its length alone when it is longer than
    /// [`Self::MAX_WITH_PICTURES`].
    pub fn is_short_enough(xml: &str) -> bool {
        xml.len() <= Self::MAX_XML
            || xml.len() <= Self::MAX_WITH_PICTURES && {
                let pictures = Self::pictures(xml);
                Self::fits(xml.len() - pictures, pictures)
            }
    }
}

/// A symbol definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    pub art: Arc<Node>,
    /// Symbol Options › Symbol Type › Dynamic Symbol: each instance may change the appearance of
    /// objects in the art and stay linked (see [`crate::symbol_overrides`]). Static by default.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub dynamic: bool,
}

/// Encoded image bytes (PNG/JPEG/WebP…) shared by image objects, and the fonts files carried for
/// type ([`crate::FileFonts`], MIME [`crate::FILE_FONT_MIME`]), which save and travel the same way.
#[derive(Serialize, Deserialize)]
pub struct ImageBlob {
    pub mime: String,
    #[serde(skip)]
    pub bytes: Arc<Vec<u8>>,
    /// A linked image's low-resolution preview (PNG, see [`links`]): what a save writes when only
    /// linked images show this blob, and what `bytes` hold while the linked file can't be read.
    #[serde(skip)]
    pub proxy: Option<Arc<Vec<u8>>>,
    /// Runtime ownership of an admitted font face. Image resources (including undo and clipboard
    /// copies) own it; cached text nodes carry only weak references.
    #[serde(skip)]
    pub file_font: std::sync::Mutex<Option<Arc<dyn crate::FileFontFace>>>,
}

impl std::fmt::Debug for ImageBlob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageBlob").field("mime", &self.mime).field("bytes", &self.bytes).field("proxy", &self.proxy).finish()
    }
}

impl Clone for ImageBlob {
    fn clone(&self) -> Self {
        let mut owner = self.file_font.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if owner.as_ref().is_some_and(|face| {
            self.mime != crate::FILE_FONT_MIME || (!std::ptr::eq(face.bytes(), self.bytes.as_slice()) && face.bytes() != self.bytes.as_slice())
        }) {
            *owner = None;
        }
        Self { mime: self.mime.clone(), bytes: self.bytes.clone(), proxy: self.proxy.clone(), file_font: std::sync::Mutex::new(owner.clone()) }
    }
}

impl PartialEq for ImageBlob {
    fn eq(&self, other: &Self) -> bool {
        self.mime == other.mime && self.bytes == other.bytes && self.proxy == other.proxy
    }
}
