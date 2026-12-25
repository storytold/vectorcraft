//! The page item members that read and set one setting of the object: `artworkKnockout`,
//! `isIsolated`, `pixelAligned`, `uRL`, `uuid`, `wrapped`, `wrapInside` and `wrapOffset`, as
//! <https://ai-scripting.docsforadobe.dev/jsobjref/PageItem/> lists them, and
//! `Document.getPageItemFromUuid`, as <https://ai-scripting.docsforadobe.dev/jsobjref/Document/>
//! lists it.
//!
//! Assigning the value a member reads runs no command and does not throw, except as the
//! `artworkKnockout` rule below says. `uuid` cannot be assigned.
//!
//! VectorCraft's own rules, which the help pages do not state:
//! - `artworkKnockout` is the Transparency panel's Knockout Group. It takes
//!   `KnockoutState.ENABLED`, `DISABLED` and `INHERITED`. On a graph's series group whose graph
//!   keeps another Knockout Group state, opacity, blend mode, isolated blending or knockout shape
//!   for it than the group has, the state the group has is a change, as with `opacity` and
//!   `blendingMode`: it replaces what the graph keeps with what the group has.
//! - `isIsolated` is true for the object that isolation mode is on. Assigning `true` isolates the
//!   object as `object.isolate` does, and `false` leaves isolation mode as `object.exitIsolation`
//!   does. Neither is an edit of the object, and both change the selection as those commands do.
//!   While a pattern is edited, `false` isolates the editing layer again, so the editing goes on.
//!   While an opacity mask is edited, `true` throws, as `object.isolate` is refused then.
//!   Leaving a Live Paint group adds the paths drawn in it to the group, as those commands do, in
//!   the run's undo step. An object that cannot be isolated throws the command's error.
//! - `pixelAligned` is Align to Pixel Grid, which a path and a compound path have. A path inside a
//!   compound path reads the compound path's value. A path made into a guide keeps the value it
//!   had and still snaps, and assigning a guide another value throws the command's error.
//! - `uRL` is the Attributes panel's URL, trimmed as `attributes.set` trims it; `""` removes it.
//! - `uuid` is the object's id in its document, the `id` that commands take, as decimal text.
//!   `getPageItemFromUuid` throws `Not found` for text that is no page item's `uuid` there,
//!   except the `uuid` a tracing had before the same run traced it again, which gives the tracing.
//!   After an undo, a new object can get the id, and so the `uuid`, of an object that was undone.
//! - `wrapped` is whether the object is a wrap object (Object › Text Wrap), and `wrapOffset` and
//!   `wrapInside` are its Offset and Invert Wrap. An object that is not a wrap object reads the
//!   options that Make gives, 6 and `false`, and assigning another value makes it a wrap object
//!   with that value.
//! - A changed `artworkKnockout`, `pixelAligned`, `wrapped`, `wrapInside` or `wrapOffset` throws
//!   `Cannot edit` for an object in a hidden or locked layer or on a locked artboard. `uRL` still
//!   changes there. A changed `pixelAligned` also throws `Cannot select` for an object that cannot
//!   be selected, such as one that is itself hidden or locked or is outside the isolated object.

use serde_json::json;
use vectorcraft_js::{Data, HostError, MemberInfo};

use super::{
    Answer, Described, Item, MAX_TEXT_BYTES, NOT_FOUND, arg, boolean, command, edit_item, get, item_ref, method, named, num, number, on_doc,
    property, read_item, refuse_protected_edit, returns, selection_ids, set_props, text, text_arg, this_doc, this_item, typed, typename, with_doc,
};
use crate::doc::{Knockout, Node, TextWrap};
use crate::script::{Host, Link};
use crate::{DocState, NodeId, NodeKind, TEXT_WRAP_OFFSET_RANGE};

/// The `KnockoutState` values an object takes, with the Knockout Group state of each.
const KNOCKOUT_STATES: [(&str, Knockout); 3] =
    [("KnockoutState.DISABLED", Knockout::Off), ("KnockoutState.ENABLED", Knockout::On), ("KnockoutState.INHERITED", Knockout::Neutral)];

fn knockout(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| {
        let name = KNOCKOUT_STATES.iter().find(|(_, k)| *k == n.knockout).map_or("KnockoutState.Unknown", |(name, _)| name);
        Ok(text(name))
    })
}

/// `artworkKnockout = KnockoutState.<STATE>`: the object's Knockout Group state. A series group of a
/// graph that keeps another state or other transparency for the group takes the state it has as a
/// change.
fn set_knockout(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let state = match arg(a, 1) {
        Data::String(s) => KNOCKOUT_STATES.iter().find(|(name, _)| *name == s.as_str()).map(|(_, k)| *k),
        _ => None,
    };
    let state = state.ok_or_else(|| HostError::Type("artworkKnockout needs KnockoutState.ENABLED, DISABLED or INHERITED".into()))?;
    let same = with_doc(h, item.doc, |_, st| {
        let d = &st.doc;
        let groups = crate::cmd::graph::series_groups_among(d, &[item.id]);
        d.node(item.id).is_some_and(|n| n.knockout == state) && !crate::cmd::graph::series_object_opacity_differs(d, &groups)
    });
    if !same {
        refuse_protected_edit(h, item)?;
    }
    set_props(h, a, |_| same, json!({"knockout": state.label()}))
}

/// The object `object.isolate` puts isolation mode on for `n`: the source group of a Shaper Group,
/// `n` itself otherwise.
fn isolation_target(n: &Node) -> NodeId {
    let source = n.extras().shaper.is_some().then(|| n.children().and_then(|c| c.first())).flatten();
    source.map_or(n.id, |c| c.id)
}

fn isolated(st: &DocState, n: &Node) -> bool {
    st.isolation == Some(isolation_target(n))
}

fn is_isolated(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |st, n| Ok(Data::Bool(isolated(st, n))))
}

/// `isIsolated = on`: isolates the object, or leaves isolation mode when it is the isolated one.
fn set_isolated(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let on = boolean(arg(a, 1), "isIsolated")?;
    let (now, editing) =
        with_doc(h, item.doc, |_, st| (st.doc.node(item.id).is_some_and(|n| isolated(st, n)), st.doc.pattern_edit.as_ref().map(|e| e.layer)));
    if now == on {
        return Ok(Data::Undefined);
    }
    // `object.exitIsolation` ends pattern editing, so isolation goes back to the editing layer
    // there. While an opacity mask is edited, isolation stays on its layer, which is no page item.
    let next = if on { Some(item.id) } else { editing };
    on_doc(h, item.doc.uid, false, |h| match next {
        Some(id) => command(h, "object.isolate", &json!({"id": id.0})),
        None => command(h, "object.exitIsolation", &json!({})),
    })?;
    Ok(Data::Undefined)
}

/// The compound path that `n` is a member of.
fn compound_of<'a>(st: &'a DocState, n: &Node) -> Option<&'a Node> {
    st.doc.parent_of(n.id).and_then(|p| st.doc.node(p)).filter(|p| matches!(p.kind, NodeKind::Compound { .. }))
}

fn aligned(st: &DocState, n: &Node) -> bool {
    compound_of(st, n).unwrap_or(n).extras().pixel_aligned
}

fn pixel_aligned(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |st, n| Ok(Data::Bool(aligned(st, n))))
}

/// `pixelAligned = on`: Align to Pixel Grid, which snaps the object at once when it is turned on.
fn set_pixel_aligned(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let on = boolean(arg(a, 1), "pixelAligned")?;
    let (same, in_compound) =
        with_doc(h, item.doc, |_, st| st.doc.node(item.id).map_or((false, false), |n| (aligned(st, n) == on, compound_of(st, n).is_some())));
    if same {
        return Ok(Data::Undefined);
    }
    if in_compound {
        return Err(HostError::Error("a path inside a compound path takes the compound path's pixelAligned".into()));
    }
    refuse_protected_edit(h, item)?;
    selection_ids(h, item.doc, arg(a, 0))?;
    edit_item(h, item, "object.setPixelAligned", &json!({"ids": [item.id.0], "on": on}))?;
    Ok(Data::Undefined)
}

fn url_of(n: &Node) -> &str {
    n.extras().attrs.as_deref().map_or("", |a| a.url.as_str())
}

fn url(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(text(url_of(n))))
}

/// `uRL = text`: the Attributes panel's URL. A number or a Boolean becomes the text `String(value)`
/// gives.
fn set_url(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let url = &text_arg(arg(a, 1), "uRL")?;
    // A file can hold a URL that is longer or has spaces around it, which the object takes back.
    if with_doc(h, item.doc, |_, st| st.doc.node(item.id).is_some_and(|n| [url.as_str(), url.trim()].contains(&url_of(n)))) {
        return Ok(Data::Undefined);
    }
    if url.len() > MAX_TEXT_BYTES {
        return Err(HostError::Range("the URL is too long".into()));
    }
    edit_item(h, item, "attributes.set", &json!({"ids": [item.id.0], "url": url}))?;
    Ok(Data::Undefined)
}

fn uuid(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(text(n.id.0.to_string())))
}

/// `Document.getPageItemFromUuid(uuid)`: the document's page item whose `uuid` is `uuid`. The `uuid`
/// a tracing had before the run traced it again gives the object that replaced it, as the
/// `PluginItem` the script holds does.
fn from_uuid(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    let Data::String(uuid) = arg(a, 1) else { return Err(HostError::Type("uuid must be a string".into())) };
    // Only the text that `uuid` gives names the object: no sign, spaces or leading zeros.
    let id = uuid.parse::<u64>().ok().filter(|n| n.to_string() == *uuid).map(NodeId);
    let id = id.map(|id| super::tracing::follow(h, doc.uid, id));
    with_doc(h, doc, |_, st| {
        let found = id.filter(|id| st.doc.node(*id).is_some_and(|n| typename(n).is_some()));
        found.map(|id| item_ref(h, st, id)).ok_or_else(|| HostError::Error(NOT_FOUND.into()))
    })
}

fn wrap_of(h: &Host, item: Item) -> Option<TextWrap> {
    with_doc(h, item.doc, |_, st| st.doc.node(item.id).and_then(|n| n.extras().wrap))
}

fn wrapped(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(Data::Bool(n.extras().wrap.is_some())))
}

/// `wrapped = on`: Object › Text Wrap › Make with its own options, or Release.
fn set_wrapped(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let on = boolean(arg(a, 1), "wrapped")?;
    if wrap_of(h, item).is_some() != on {
        refuse_protected_edit(h, item)?;
        let id = if on { "object.textWrap.make" } else { "object.textWrap.release" };
        edit_item(h, item, id, &json!({"ids": [item.id.0]}))?;
    }
    Ok(Data::Undefined)
}

fn wrap_offset(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(num(n.extras().wrap.unwrap_or_default().offset)))
}

/// `wrapOffset = points`: Text Wrap Options' Offset.
fn set_wrap_offset(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let offset = number(arg(a, 1), "wrapOffset")?;
    let now = wrap_of(h, item).unwrap_or_default();
    // A file can hold an offset outside the range, which the object takes back.
    if offset != now.offset && !TEXT_WRAP_OFFSET_RANGE.contains(&offset) {
        let (lo, hi) = (TEXT_WRAP_OFFSET_RANGE.start(), TEXT_WRAP_OFFSET_RANGE.end());
        return Err(HostError::Range(format!("wrapOffset must be from {lo} to {hi}")));
    }
    set_wrap(h, item, now, TextWrap { offset, ..now })
}

fn wrap_inside(h: &Host, a: &[Data]) -> Answer {
    read_item(h, a, |_, n| Ok(Data::Bool(n.extras().wrap.unwrap_or_default().invert)))
}

/// `wrapInside = on`: Text Wrap Options' Invert Wrap.
fn set_wrap_inside(h: &Host, a: &[Data]) -> Answer {
    let item = this_item(h, a)?;
    let invert = boolean(arg(a, 1), "wrapInside")?;
    let now = wrap_of(h, item).unwrap_or_default();
    set_wrap(h, item, now, TextWrap { invert, ..now })
}

/// Gives the object the wrap options `new` when they are not the ones it reads, `now`.
fn set_wrap(h: &Host, item: Item, now: TextWrap, new: TextWrap) -> Answer {
    if new != now {
        refuse_protected_edit(h, item)?;
        // An option `now` holds is not sent: a file can hold an offset outside the range the
        // command takes.
        let mut p = json!({"ids": [item.id.0]});
        if new.offset != now.offset {
            p["offset"] = json!(new.offset);
        }
        if new.invert != now.invert {
            p["invert"] = json!(new.invert);
        }
        edit_item(h, item, "object.textWrap.options", &p)?;
    }
    Ok(Data::Undefined)
}

/// The members this module adds to `PageItem`'s.
pub(super) fn page_item_members(l: &Link) -> Vec<Described> {
    let offsets = MemberInfo { min: Some(*TEXT_WRAP_OFFSET_RANGE.start()), max: Some(*TEXT_WRAP_OFFSET_RANGE.end()), ..typed("number") };
    named(vec![
        ("artworkKnockout", property(l, knockout, set_knockout), typed("KnockoutState")),
        ("isIsolated", property(l, is_isolated, set_isolated), typed("boolean")),
        ("pixelAligned", property(l, pixel_aligned, set_pixel_aligned), typed("boolean")),
        ("uRL", property(l, url, set_url), typed("string")),
        ("uuid", get(l, uuid), typed("string")),
        ("wrapInside", property(l, wrap_inside, set_wrap_inside), typed("boolean")),
        ("wrapOffset", property(l, wrap_offset, set_wrap_offset), offsets),
        ("wrapped", property(l, wrapped, set_wrapped), typed("boolean")),
    ])
}

/// The members this module adds to `Document`'s.
pub(super) fn document_members(l: &Link) -> Vec<Described> {
    named(vec![("getPageItemFromUuid", method(l, from_uuid), returns("PageItem", &[("uuid", "string")]))])
}
