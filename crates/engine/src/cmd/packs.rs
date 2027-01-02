//! Language packs as commands (#4936): list, install and remove the packs that spell-check, and in
//! some languages hyphenate, languages other than English ([`crate::packs`]). They open nothing and
//! never turn downloading on: an install needs the Craft apps' shared download setting, which only
//! the person using an app turns on.

use serde_json::{Value, json};

use vectorcraft_doc::{NodeId, NodeKind};

use super::typemenu::all_texts;
use super::{CommandSpec, EngineError, Result, Session, always, bad, cmd, text_param};
use crate::packs::{self, Outcome};

/// The Language pack commands.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "proof.packs",
            "Language Packs",
            [],
            None,
            "{refresh?: bool (fetch the pinned pack index again; needs downloading on; refused under automation roots; in the desktop app it runs in the background: see refreshing)} the Language packs that spell-check and, where they have patterns, hyphenate languages other than English, shared by the Craft apps → {packs: [{locale, name, size: bytes, licence: SPDX, class, spelling: bool (it has a dictionary), hyphenation: bool (it has patterns, which break type in its language, except in French, Spanish, Dutch, Danish, Finnish, Estonian, Lithuanian, Slovak, Slovenian, Greek, Ukrainian, Hindi, Marathi, Gujarati, Bengali, Punjabi, Tamil, Telugu, Kannada, Malayalam, Odia and Assamese, which keep VectorCraft's own patterns, and in Sanskrit, Nepali, Konkani, Maithili, Bhojpuri and Kashmiri, written in Devanagari, which break between orthographic syllables and take only a pack's exception words), installed: bool}…] (the index fetched last; empty before the first fetch), installed: [{locale, name, licence}…] (the packs spelling and hyphenation use), installing: [{locale, done, total}…] (bytes), refreshing: bool, errors: {locale: message} (the last failure of each install or removal; \"\": of the index fetch), downloads: bool (the person allowed downloading), indexOverride: string|null (a test index used instead of the pinned one), available: bool (there is a font store folder to install into), missing: [{lang, locale: string|null, hyphenation: bool}…] (the languages of the front document's visible, unlocked type that have no dictionary, or that name a region (`pt-PT`) and are spelled with the installed pack of another one (`pt-br`) while the index lists one that matches the tag better and would replace it: each with the locale of the pack that has its dictionary, null before the index is first fetched, and whether hyphenation needs the pack too: the language has no break points without a pack and gets them from this one, which before the index is first fetched is known only for German, Italian, Polish and Portuguese; a language the fetched index has no dictionary for is left out; at most 16, in the order of the type, except that other Portuguese (`pt`, `pt-US`) comes after Portuguese of Brazil or of a region that writes as Portugal does (`pt-PT`, `pt-AO`), which takes its place when the list is full)}",
            always,
            list
        ),
        cmd!(
            query "proof.installPack",
            "Install Language Pack",
            [],
            None,
            "{locale: language tag (a pack's locale from proof.packs, like nl or pt-br)} downloads the pack, checks its sha256 and installs it; spelling in that language uses it at once, in every open document, and so does hyphenation when the pack has patterns that the language reads (see hyphenation in proof.packs). Needs downloading on, which only the person using a Craft app can turn on. Refused under automation roots (the store is outside them). Opens nothing. In the desktop app it runs in the background → {locale, started: true}: follow it with proof.packs (installing, then installed or errors); elsewhere it keeps typing in progress as its own undo step and returns once installed → {locale, installed: true, warning?, warningDetails? (as text.rescanFonts reports)}",
            always,
            install
        ),
        cmd!(
            query "proof.removePack",
            "Remove Language Pack",
            [],
            None,
            "{locale} removes the installed pack (not while it installs; refused under automation roots); that language is no longer checked or hyphenated with it, and typing in progress is kept as its own undo step first → {locale, installed: false, warning?, warningDetails? (as in proof.installPack)}",
            always,
            remove
        ),
    ]
}

fn locale_param(p: &Value, command: &str) -> Result<String> {
    let raw = text_param(p, "locale", command)?.ok_or_else(|| bad(command, "`locale` (a language tag like nl) is required"))?;
    packs::parse_locale(raw).map_err(|e| bad(command, e))
}

fn list(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "proof.packs";
    match p.get("refresh") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => {}
        Some(Value::Bool(true)) => {
            not_confined(C)?;
            packs::refresh().map_err(EngineError::Other)?;
        }
        Some(_) => return Err(bad(C, "`refresh` must be true or false")),
    }
    // The jobs before the installed packs: an install makes craft-proof read its pack before it
    // leaves the jobs, so one that ends between the two reads is in one list or the other.
    let packs::Status { installing, refreshing, errors } = packs::status();
    let installed = craft_proof::packs::installed();
    let backend = packs::backend();
    let rows: Vec<Value> = packs::available()
        .iter()
        .map(|p| {
            json!({
                "locale": p.locale, "name": p.name, "size": p.size, "licence": p.licence, "class": p.class,
                "spelling": p.spelling, "hyphenation": p.hyphenation,
                "installed": installed.iter().any(|i| i.locale == p.locale),
            })
        })
        .collect();
    Ok(json!({
        "packs": rows,
        "installed": installed.iter().map(|i| json!({"locale": i.locale, "name": i.name, "licence": i.licence})).collect::<Vec<_>>(),
        "installing": installing.iter().map(|(l, done, total)| json!({"locale": l, "done": done, "total": total})).collect::<Vec<_>>(),
        "refreshing": refreshing,
        "errors": errors,
        "downloads": backend.as_ref().is_some_and(|b| b.downloads_on()),
        "indexOverride": backend.as_ref().and_then(|b| b.index_override()),
        "available": backend.is_some(),
        "missing": missing(s)
            .iter()
            .map(|m| json!({"lang": m.tag, "locale": m.pack.as_ref().map(|p| &p.locale), "hyphenation": m.hyphenation}))
            .collect::<Vec<_>>(),
    }))
}

/// The languages of the front document's type (the type spell check reads: visible, unlocked) that
/// have no dictionary yet, or only the pack of another region, with the pack for each
/// ([`packs::missing_of`]): what the missing-pack bar offers, and `proof.packs`'s `missing`.
pub fn missing(s: &Session) -> Vec<packs::Missing> {
    let Ok(st) = s.doc() else { return Vec::new() };
    let texts = all_texts(&st.doc);
    let runs = texts.iter().filter_map(|id| match st.doc.node(*id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => Some(t.runs.iter()),
        _ => None,
    });
    packs::missing_of(runs.flatten().filter_map(|r| r.style.language.as_deref()))
}

/// Refuses `command` for a caller confined to automation roots: the packs are written into the font
/// store the Craft apps share, which is outside them.
fn not_confined(command: &str) -> Result<()> {
    if crate::file_access::current().is_some() {
        return Err(EngineError::Other(format!(
            "automation path rejected: {command} writes the Language packs into the font store the Craft apps share, outside the automation roots"
        )));
    }
    Ok(())
}

fn install(s: &mut Session, p: &Value) -> Result<Value> {
    let locale = locale_param(p, "proof.installPack")?;
    not_confined("proof.installPack")?;
    // An install in the background reaches a document once its typing has ended.
    if !packs::runs_in_background() {
        super::variablecmds::settle_typing(s)?;
    }
    let before = super::font_reflow_selection(s);
    match packs::install(&locale).map_err(EngineError::Other)? {
        Outcome::Started => Ok(json!({"locale": locale, "started": true})),
        Outcome::Done => Ok(laid_out_again(s, before, json!({"locale": locale, "installed": true}))),
    }
}

/// `reply` of a command that changed the packs, once every open document's type is laid out with
/// them, with the warnings of [`super::fonts::measure_again`], which keeps the selected text `before`.
fn laid_out_again(s: &mut Session, before: Option<(NodeId, usize, usize)>, mut reply: Value) -> Value {
    super::fonts::include_reflow_warnings(&mut reply, &super::fonts::measure_again(s, before));
    reply
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    let locale = locale_param(p, "proof.removePack")?;
    not_confined("proof.removePack")?;
    // Typing in progress is its own undo step, so the caret follows its text into another frame.
    super::variablecmds::settle_typing(s)?;
    let before = super::font_reflow_selection(s);
    packs::remove(&locale).map_err(EngineError::Other)?;
    Ok(laid_out_again(s, before, json!({"locale": locale, "installed": false})))
}
