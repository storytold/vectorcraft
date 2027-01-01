//! What the dialogs and panels of this crate use of the app's `panels`.

pub mod actions;
pub mod artboards;
pub mod asset_export;
pub mod attributes;
pub mod character;
pub mod color;
pub mod layers;
pub mod learn;
pub mod memo;
pub mod opentype;
pub mod properties;
pub mod rename_key;
pub mod repeater;
pub mod stroke;
pub mod svg_interactivity;
pub mod swatches;
pub mod symbols;
pub mod transform;

pub use vectorcraft_tools::params::color_json;

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use craft::color_ui::ui::ChannelRule;
use craft::theme::Srgba;
use craft::ui::runtime::env::Label;
use craft::ui::sections::{HeaderStrength, Section};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, Node};
use vectorcraft_render::DefinitionsKey;

/// [`crate::i18n::label_or_name`] in the UI language.
pub fn label_or_name(s: &str, built_in: bool) -> &str {
    crate::i18n::label_or_name(crate::i18n::current(), s, built_in)
}

/// Paint as command params (`{color}`, `{swatch, tint?}`, `{none}`, `{gradient}` (lossless) or
/// `{pattern}`).
pub fn paint_params(p: &Paint) -> Value {
    match p {
        Paint::None => json!({"none": true}),
        Paint::Solid { swatch: Some(n), tint, .. } if *tint < 1.0 => json!({"swatch": n, "tint": tint * 100.0}),
        Paint::Solid { swatch: Some(n), .. } => json!({"swatch": n}),
        Paint::Solid { color, .. } => json!({"color": color_json(color)}),
        Paint::Gradient(g) => json!({"gradient": vectorcraft_tools::params::gradient_params(g)}),
        Paint::Pattern { pattern, .. } => json!({"pattern": pattern}),
    }
}

/// Egui colour of a document colour.
pub fn c32(c: &Color) -> egui::Color32 {
    let [r, g, b, _] = c.to_rgba8(1.0);
    egui::Color32::from_rgb(r, g, b)
}

/// A document colour as the framework's colour type: its sRGB, opaque.
pub fn srgba(c: &Color) -> Srgba {
    let [r, g, b, _] = c.to_rgba8(1.0);
    Srgba::rgb(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0)
}

/// A colour channel row's rule over `range` in whole steps, as the alpha row steps.
pub fn whole_steps(range: std::ops::RangeInclusive<f64>) -> ChannelRule {
    let mut rule = ChannelRule::ALPHA;
    rule.range = range;
    rule
}

/// A section of a panel or dialog under its heading in label text: the reference app's section headings are regular
/// weight, not bold.
pub fn section<'a>(title: impl Into<Label>) -> Section<'a> {
    Section::fixed(title).strength(HeaderStrength::Normal)
}

/// The active color conversions and registered profile contents used by panel pictures.
pub fn color_key() -> u64 {
    vectorcraft_render::color_settings_key(&vectorcraft_color::cms::active())
}

/// What pictures of art show besides the document: [`color_key`], the installed plug-ins, whose effects the art can hold,
/// and pure CMYK black as the canvas shows it ([`vectorcraft_render::rich_black_on_screen`]).
pub fn picture_key() -> u64 {
    picture_key_of(&vectorcraft_color::cms::active())
}

/// [`picture_key`] for a picture that is drawn with the color conversions `cms`, such as those of its own document.
pub fn picture_key_of(cms: &vectorcraft_color::cms::Cms) -> u64 {
    let mut h = DefaultHasher::new();
    vectorcraft_render::color_settings_key(cms).hash(&mut h);
    vectorcraft_plugins::registry::revision().hash(&mut h);
    vectorcraft_render::rich_black_on_screen().hash(&mut h);
    h.finish()
}

/// The version of the symbols, patterns, brushes, images and swatches that art of `doc` draws by name, worked out once
/// for a version of the document. Other definitions never get the same number, so a picture can be kept under it.
pub fn definitions(doc: &Arc<Document>) -> u64 {
    thread_local! {
        static MEMO: RefCell<memo::Memo<Document, u64>> = RefCell::new(memo::Memo::default());
    }
    // The memo's weak reference moves an edited document to another address, so the address alone names the version.
    *MEMO.with(|m| m.borrow_mut().get(doc, 0, || definitions_version(DefinitionsKey::of(doc))))
}

/// The number of the definitions `key` stands for: the one they had, while they are among the last [`DEFINITIONS`], or
/// else a new one.
fn definitions_version(key: DefinitionsKey) -> u64 {
    thread_local! {
        static KNOWN: RefCell<Vec<(DefinitionsKey, u64)>> = const { RefCell::new(Vec::new()) };
    }
    KNOWN.with(|known| {
        let mut known = known.borrow_mut();
        // A kept key holds the addresses it counts, so an equal key counts the same art and pixels.
        if let Some(at) = known.iter().position(|(kept, _)| kept.key() == key.key()) {
            let hit = known.remove(at);
            let version = hit.1;
            known.push(hit);
            return version;
        }
        if known.len() >= DEFINITIONS {
            known.remove(0);
        }
        let version = memo::next_version();
        known.push((key, version));
        version
    })
}

/// How many versions of definitions [`definitions`] remembers, across the open documents and their edits.
const DEFINITIONS: usize = 32;

/// The version of object `node`: the same number while the object is unchanged, and never another object's.
pub fn node_version(node: &Arc<Node>) -> u64 {
    thread_local! {
        static VERSIONS: RefCell<memo::Versions<Node>> = RefCell::new(memo::Versions::default());
    }
    VERSIONS.with(|v| v.borrow_mut().of(node))
}
