//! Image Tools (`addon.image.*`), a built-in add-on. Remove Background makes the background of the
//! selected images transparent in their own pixels, as one undo step. The background is the most
//! common color along an image's edges, the average of its four corners, or colors the caller
//! picks. It is cleared where it reaches in from an edge, or wherever it is. The work is done here,
//! on the pixels; nothing is sent anywhere. Color Mask ([`mask`]) hides colors matched the same
//! way while the image keeps its pixels. They are VectorCraft additions. Its submenu (Object ›
//! Plug-ins › Image Tools) and dialogs are the UI's.

mod mask;
#[cfg(test)]
mod tests;

pub(crate) use mask::{
    MaskPixels, colors_in_numbers_of as mask_colors_in_numbers_of, hides_its_colors, recolored as recolored_color_mask,
    refresh as refresh_color_masks, set_hidden_colors,
};

use std::collections::{HashMap, HashSet};

use super::super::paint::{PROCESS_ON_TRANSPARENCY, colorized_with_process};
use super::super::{CommandSpec, ObjectKinds, Result, Session, bad, checked_ids_param, cmd};
use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_doc::{ImageBlob, ImageObject, NodeId, NodeKind};

#[cfg(test)]
use vectorcraft_addons::image::DECODES;
use vectorcraft_addons::image::{Cleared, cmyk_refusal, decode};
pub(crate) use vectorcraft_addons::image::{DecodedImages, Settings, clear};

/// Remove Background's command.
pub const REMOVE_BACKGROUND: &str = "addon.image.removeBackground";
const C: &str = REMOVE_BACKGROUND;

pub fn specs() -> Vec<CommandSpec> {
    let mut v = vec![cmd!(
        "addon.image.removeBackground",
        "Remove Background…",
        ["Object", "Plug-ins", "Image Tools"],
        None,
        "{background?: \"edges\" (default: the most common color along the image's edges; nothing is cleared when the edges hold at least as many clear pixels as pixels of that color) | \"corners\" (the average of the image's four corner pixels that are not clear; nothing is cleared when all four are clear) | \"colors\" (the colors in `colors`), colors?: [color…] or one string of them (split by commas, spaces, tabs or line breaks; 1 to 16 colors, each a hex color \"#rrggbb\" or \"#rgb\" with or without the # or one of black, white, red, green and blue; needed with background: colors, and checked but not used with edges or corners), contiguous?: bool (true: only background pixels that reach in from an edge are cleared; false: they are cleared wherever they are; true), match?: \"distance\" (default: a color's RGB distance from a background color) | \"channels\" (its largest difference on one of red, green and blue), tolerance?: 0..100 (with distance, % of the largest RGB distance; with channels, % of 255 steps on one channel; a pixel this near a background color is cleared, and so is, with background: colors, a 16-bit pixel that rounds to one of `colors` at 8 bits; 10), softness?: 0..100 (% past the tolerance over which pixels fade from cleared to kept; 10), ids?: [id…] (default: the selected images)} make the background of each image transparent in its own pixels, as one undo step: the image stays an image, embedded as a PNG with an alpha channel at the depth of its pixels (16-bit images keep 16 bits and grayscale images stay gray) with the source's color profile and resolution, and a linked image is embedded; a CMYK image, a linked image that shows its preview (embed or relink it first), an image too large to change, a result with no pixel left, and a grayscale image colorized with a process color (which can't colorize gray pixels with transparency) are refused, and an image whose pixels do not change is left as it is (no undo step when none changes) → {changed: the images changed, ids, cleared: the pixels made fully clear in them}",
        can_remove_background,
        remove_background
    )];
    v.extend(mask::specs());
    v
}

fn can_remove_background(s: &Session) -> std::result::Result<(), String> {
    images(s, &json!({}), C).map(|_| ()).map_err(|error| error.to_string())
}

fn remove_background(s: &mut Session, p: &Value) -> Result<Value> {
    let settings = Settings::read(p, C)?;
    // A preview step keeps the pixels it decodes for the next step; other runs keep none.
    let mut kept = std::mem::take(&mut s.decoded_images);
    let previewing = s.previewing;
    let found = changes(s, p, &settings, previewing.then_some(&mut kept));
    s.decoded_images = kept;
    let changes = found?;
    let ids: Vec<u64> = changes.iter().map(|(id, ..)| id.0).collect();
    let made_clear: u64 = changes.iter().map(|(_, out, _)| out.cleared).sum();
    if !changes.is_empty() {
        s.edit("Remove Background", |d, _| {
            for (id, out, xf) in changes {
                let key = out.blob.content_key();
                d.images.entry(key.clone()).or_insert(out.blob);
                if let Some(NodeKind::Image(im)) = d.node_mut(id).map(|n| &mut n.kind) {
                    im.key = key;
                    (im.width, im.height, im.xf) = (out.width, out.height, xf);
                    im.link = None;
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({ "changed": ids.len(), "ids": ids, "cleared": made_clear }))
}

/// The images `p` names (`ids`, or the selected images) whose pixels change, each with its pixels
/// cleared as `settings` say and the transform that keeps its place and size. Decoded pixels are
/// taken from and kept in `kept` when it is given.
fn changes(s: &Session, p: &Value, settings: &Settings, mut kept: Option<&mut DecodedImages>) -> Result<Vec<(NodeId, Cleared, Affine)>> {
    let images = images(s, p, C)?;
    // The result has an alpha channel, which a grayscale image colorized with a process color
    // can't take. The pixels that are cleared are checked, the image's own, not the ones a color
    // mask shows.
    let st = s.doc()?;
    for (id, _, blob) in &images {
        if blob.gray_source().is_some() && st.doc.node(*id).is_some_and(|n| colorized_with_process(&st.doc, n)) {
            return Err(bad(C, PROCESS_ON_TRANSPARENCY));
        }
    }
    // Each image's pixels once, however many objects show them.
    let mut cleared: HashMap<&str, Option<Cleared>> = HashMap::new();
    let mut changes = vec![];
    for (id, im, blob) in images {
        let out = match cleared.get(im.key.as_str()) {
            Some(out) => out.clone(),
            None => {
                let out = clear(blob, settings, kept.as_deref_mut(), C)?;
                cleared.insert(&im.key, out.clone());
                out
            }
        };
        if let Some(out) = out {
            // A file read at another size than the object's keeps the object's place and size.
            let xf = if (out.width, out.height) == (im.width, im.height) {
                im.xf
            } else {
                im.xf * Affine::scale_non_uniform(f64::from(im.width) / f64::from(out.width), f64::from(im.height) / f64::from(out.height))
            };
            changes.push((id, out, xf));
        }
    }
    Ok(changes)
}

/// The image objects command `cmd` acts on (`ids`, each once, or the selected images), each with
/// its pixels, all checked before any is decoded: an object that is not an image, missing pixels,
/// a linked image that shows its preview and a CMYK image are errors, as is no image at all.
fn images<'a>(s: &'a Session, p: &Value, cmd: &str) -> Result<Vec<(NodeId, &'a ImageObject, &'a ImageBlob)>> {
    let st = s.doc()?;
    let mut images = vec![];
    for id in targets(s, p, cmd)? {
        let Some(NodeKind::Image(im)) = st.doc.node(id).map(|n| &n.kind) else { continue };
        let blob = st.doc.images.get(&im.key).ok_or_else(|| bad(cmd, "the image's pixels are missing"))?;
        // The preview stands in for a file that hasn't been read, or that is kept at its preview.
        if im.link.is_some() && blob.is_proxy() {
            return Err(bad(cmd, "the linked image shows its preview: embed or relink it first"));
        }
        if blob.is_cmyk() {
            return Err(cmyk_refusal(cmd));
        }
        images.push((id, &**im, blob));
    }
    Ok(images)
}

/// The image objects command `cmd` acts on: `ids`, each once, or the selected images. An object in
/// `ids` that is not an image is an error, as is no image at all.
fn targets(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    let ids: Vec<NodeId> = if p.get("ids").is_some_and(|v| !v.is_null()) {
        // Each image once, however often `ids` names it.
        let mut given = HashSet::new();
        let ids: Vec<NodeId> = checked_ids_param(s, p, "ids", cmd)?.into_iter().filter(|id| given.insert(*id)).collect();
        if let Some(id) = ids.iter().find(|id| !matches!(st.doc.node(**id).map(|n| &n.kind), Some(NodeKind::Image(_)))) {
            return Err(bad(cmd, format!("object {} is not an image", id.0)));
        }
        ids
    } else if st.selects_none(ObjectKinds::IMAGE) {
        vec![]
    } else {
        st.selection.objects.iter().copied().filter(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Image(_)))).collect()
    };
    if ids.is_empty() {
        return Err(bad(cmd, "select an image"));
    }
    Ok(ids)
}
