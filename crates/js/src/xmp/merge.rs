//! What copying a value onto one that is there makes, for `XMPUtils.appendProperties`,
//! `duplicateSubtree` and `separateArrayItems`, and which properties are internal.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use super::tree::{Data, Field, Tree};
use super::{DC, Form, PDF, PHOTOSHOP, XMP};

/// The XMP media management namespace.
const XMP_MM: &str = "http://ns.adobe.com/xap/1.0/mm/"; // brand-ok: the XMP namespace the files use
/// The XMP paged-text namespace.
const XMP_PAGED_TEXT: &str = "http://ns.adobe.com/xap/1.0/t/pg/"; // brand-ok: the XMP namespace the files use
/// The XMP dynamic media namespace.
const XMP_DM: &str = "http://ns.adobe.com/xmp/1.0/DynamicMedia/"; // brand-ok: the XMP namespace the files use
/// The namespace of the raw image settings.
const RAW: &str = "http://ns.adobe.com/camera-raw-settings/1.0/"; // brand-ok: the XMP namespace the files use
const TIFF: &str = "http://ns.adobe.com/tiff/1.0/"; // brand-ok: the XMP namespace the files use
const EXIF: &str = "http://ns.adobe.com/exif/1.0/"; // brand-ok: the XMP namespace the files use
/// The namespace of the Exif 2.21 properties and later ones, which CIPA DC-010 (2017), table 1, names.
const EXIF_EX: &str = "http://cipa.jp/exif/1.0/";

/// The external properties of [`XMP_DM`].
const DM_EXTERNAL: [&str; 36] = [
    "album",
    "altTapeName",
    "altTimecode",
    "artist",
    "cameraAngle",
    "cameraLabel",
    "cameraModel",
    "cameraMove",
    "client",
    "comment",
    "composer",
    "director",
    "directorPhotography",
    "discNumber",
    "engineer",
    "genre",
    "good",
    "instrument",
    "logComment",
    "lyrics",
    "partOfCompilation",
    "projectName",
    "releaseDate",
    "scene",
    "shotDate",
    "shotDay",
    "shotLocation",
    "shotName",
    "shotNumber",
    "shotSize",
    "speakerPlacement",
    "takeNumber",
    "tapeName",
    "trackNumber",
    "videoAlphaMode",
    "videoAlphaPremultipleColor",
];

/// Is the top-level property `name` in `ns` an internal one, whose value an application sets, as
/// chapter 4 of the XMP Specification Part 2
/// (<https://raw.githubusercontent.com/adobe/XMP-Toolkit-SDK/main/docs/XMPSpecificationPart2.pdf>)
/// lists them? A property it does not name is external.
pub(crate) fn is_internal(ns: &str, name: &str) -> bool {
    match ns {
        DC => matches!(name, "format" | "language" | "relation"),
        XMP => matches!(name, "BaseURL" | "CreatorTool" | "MetadataDate" | "ModifyDate" | "Thumbnails"),
        PDF => matches!(name, "PDFVersion" | "Producer"),
        PHOTOSHOP => matches!(name, "ColorMode" | "ICCProfile"),
        XMP_MM | XMP_PAGED_TEXT | RAW | EXIF_EX => true,
        XMP_DM => !DM_EXTERNAL.contains(&name),
        TIFF => !matches!(name, "Artist" | "Copyright" | "ImageDescription"),
        EXIF => name != "UserComment",
        _ => false,
    }
}

/// How a value is copied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct How {
    /// A value that is there is replaced. Otherwise it is kept, and an array or a structure gains
    /// what it lacks.
    pub(crate) replace: bool,
    /// An empty new value deletes the one that is there, and is never added.
    pub(crate) delete_empty: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Merged {
    Same,
    Changed,
    /// The value that is there is to be deleted.
    Gone,
}

/// Is `tree` an empty text, or an array or a structure with nothing but empty values?
pub(crate) fn is_blank(tree: &Tree) -> bool {
    match &tree.data {
        Data::Simple { text, .. } => text.is_empty(),
        Data::Array { items, .. } => items.iter().all(is_blank),
        Data::Struct(fields) => fields.iter().all(|f| is_blank(&f.tree)),
        Data::Kept { .. } => false,
    }
}

/// Does copying `new` delete the value that is there, whatever it is? One that is replaced goes when
/// `new` has nothing but empty values. One that is merged goes when `new` itself is empty; an empty
/// field or language of `new` deletes only the one of its name ([`merge`]).
pub(crate) fn deletes(new: &Tree, how: How) -> bool {
    let empty = match &new.data {
        Data::Simple { .. } | Data::Kept { .. } => is_blank(new),
        Data::Array { .. } | Data::Struct(_) => new.is_leaf() || (how.replace && is_blank(new)),
    };
    how.delete_empty && empty
}

/// Takes the empty values out of `tree` at every depth.
pub(crate) fn prune(tree: &mut Tree) {
    match &mut tree.data {
        Data::Array { items, .. } => {
            items.retain(|item| !is_blank(item));
            items.iter_mut().for_each(prune);
        }
        Data::Struct(fields) => {
            fields.retain(|f| !is_blank(&f.tree));
            fields.iter_mut().for_each(|f| prune(&mut f.tree));
        }
        Data::Simple { .. } | Data::Kept { .. } => {}
    }
}

/// Copies `new` onto `old`. Without [`How::replace`], a structure gains the fields it lacks, and the
/// fields both have are merged in turn; a language alternative gains the languages it lacks, and any
/// other array the items it holds no equal of; and values of different kinds leave `old` as it is. A
/// value whose last field or language is deleted is deleted too.
pub(crate) fn merge(old: &mut Tree, mut new: Tree, how: How) -> Merged {
    if deletes(&new, how) {
        return Merged::Gone;
    }
    let changed = if how.replace {
        if how.delete_empty {
            prune(&mut new);
        }
        let changed = *old != new;
        *old = new;
        changed
    } else {
        let languages = |t: &Tree| t.is_alt_text() && !t.is_leaf();
        let (from, to, bare) = (languages(&new), languages(old), old.is_leaf());
        let changed = match (&mut old.data, new.data) {
            (Data::Struct(old), Data::Struct(new)) => merge_fields(old, new, how),
            (Data::Array { items: old, .. }, Data::Array { items: new, .. }) if from && to => merge_languages(old, new, how),
            (Data::Array { items: old, .. }, Data::Array { items: new, .. }) if from == to || bare => merge_items(old, new, how),
            _ => false,
        };
        if changed && old.is_leaf() {
            return Merged::Gone;
        }
        changed
    };
    if changed { Merged::Changed } else { Merged::Same }
}

/// `tree` as it is added, `None` when it is not.
fn added(mut tree: Tree, how: How) -> Option<Tree> {
    if how.delete_empty {
        if is_blank(&tree) {
            return None;
        }
        prune(&mut tree);
    }
    Some(tree)
}

fn merge_fields(old: &mut Vec<Field>, new: Vec<Field>, how: How) -> bool {
    let found: Vec<Option<usize>> = {
        let mut places = HashMap::with_capacity(old.len());
        for (at, f) in old.iter().enumerate() {
            places.entry((&*f.ns, f.name.as_str())).or_insert(at);
        }
        new.iter().map(|f| places.get(&(&*f.ns, f.name.as_str())).copied()).collect()
    };
    let mut changed = false;
    let mut gone = Vec::new();
    for (Field { ns, name, tree }, at) in new.into_iter().zip(found) {
        match at.and_then(|at| old.get_mut(at)) {
            Some(there) => match merge(&mut there.tree, tree, how) {
                Merged::Same => {}
                Merged::Changed => changed = true,
                Merged::Gone => gone.push((ns, name)),
            },
            None => {
                if let Some(tree) = added(tree, how) {
                    old.push(Field { ns, name, tree });
                    changed = true;
                }
            }
        }
    }
    if !gone.is_empty() {
        let gone: HashSet<(&str, &str)> = gone.iter().map(|(ns, name)| (&**ns, name.as_str())).collect();
        old.retain(|f| !gone.contains(&(&*f.ns, f.name.as_str())));
        changed = true;
    }
    changed
}

/// Adds the simple `items` whose texts `old` lacks, and says whether there was one.
pub(crate) fn add_texts(old: &mut Vec<Tree>, items: Vec<Tree>) -> bool {
    let lacking: Vec<bool> = {
        let mut held: HashSet<&str> = old.iter().filter_map(Tree::text).collect();
        items.iter().map(|item| item.text().is_some_and(|text| held.insert(text))).collect()
    };
    let len = old.len();
    old.extend(items.into_iter().zip(lacking).filter_map(|(item, lacking)| lacking.then_some(item)));
    old.len() != len
}

/// Are the parts of `tree` in the order [`order`] gives them?
fn is_ordered(tree: &Tree) -> bool {
    let in_order = |fields: &[Field]| fields.is_sorted_by(|a, b| (&a.ns, &a.name) <= (&b.ns, &b.name)) && fields.iter().all(|f| is_ordered(&f.tree));
    in_order(&tree.quals)
        && match &tree.data {
            Data::Array { form, items } => items.iter().all(is_ordered) && (*form != Form::Bag || items.is_sorted()),
            Data::Struct(fields) => in_order(fields),
            Data::Simple { .. } | Data::Kept { .. } => true,
        }
}

/// Puts the parts of `tree` whose order means nothing in one order: its qualifiers, the fields of a
/// structure and the items of an unordered array.
fn order(tree: &mut Tree) {
    let in_order = |fields: &mut Vec<Field>| {
        fields.iter_mut().for_each(|f| order(&mut f.tree));
        fields.sort_by(|a, b| (&a.ns, &a.name).cmp(&(&b.ns, &b.name)));
    };
    in_order(&mut tree.quals);
    match &mut tree.data {
        Data::Array { form, items } => {
            items.iter_mut().for_each(order);
            if *form == Form::Bag {
                items.sort();
            }
        }
        Data::Struct(fields) => in_order(fields),
        Data::Simple { .. } | Data::Kept { .. } => {}
    }
}

/// `tree` as it is compared with another: two values that differ only in the order of parts whose order
/// means nothing are the same.
fn compared(tree: &Tree) -> Cow<'_, Tree> {
    if is_ordered(tree) {
        return Cow::Borrowed(tree);
    }
    let mut tree = tree.clone();
    order(&mut tree);
    Cow::Owned(tree)
}

fn merge_items(old: &mut Vec<Tree>, new: Vec<Tree>, how: How) -> bool {
    // An item is compared as it would be added.
    let new: Vec<Tree> = new.into_iter().filter_map(|item| added(item, how)).collect();
    let lacking: Vec<bool> = {
        let mut held: HashSet<Cow<Tree>> = old.iter().map(compared).collect();
        new.iter().map(|item| held.insert(compared(item))).collect()
    };
    let len = old.len();
    old.extend(new.into_iter().zip(lacking).filter_map(|(item, lacking)| lacking.then_some(item)));
    old.len() != len
}

fn merge_languages(old: &mut Vec<Tree>, new: Vec<Tree>, how: How) -> bool {
    let language = |item: &Tree| item.lang().unwrap_or("").to_ascii_lowercase();
    let mut held: HashSet<String> = old.iter().map(language).collect();
    let mut gone = HashSet::new();
    let mut changed = false;
    for item in new {
        let lang = language(&item);
        if how.delete_empty && is_blank(&item) {
            if held.contains(&lang) {
                gone.insert(lang);
            }
            continue;
        }
        // The default language comes first.
        let at = if lang == "x-default" { 0 } else { old.len() };
        if held.insert(lang)
            && let Some(item) = added(item, how)
        {
            old.insert(at, item);
            changed = true;
        }
    }
    if !gone.is_empty() {
        old.retain(|item| !gone.contains(&language(item)));
        changed = true;
    }
    changed
}
