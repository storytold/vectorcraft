//! Colour management: Edit → Color Settings / Assign Profile, document colour mode conversion
//! through the CMS, gamut checks, View → Proof Setup / Proof Colors / Overprint Preview, the
//! Separations Preview panel, Overprint Black and spot swatches.
//!
//! Colour settings and the proof view are process-wide (`vectorcraft_color::cms::active`,
//! `vectorcraft_render::proof::view`). A document's assigned profiles are stored in
//! `Document::color_profiles` (files before format v3: `Document.unknown["colorProfiles"]`) and
//! take the place of the working spaces in the active settings while the document is in front
//! ([`use_front_profiles`]): when they are assigned, when the working settings change, and when the
//! document comes to the front or its assignment comes back (an open, a switch, a close, a revert,
//! an undo or a rollback, [`Session::sync_front_profiles`]); the working spaces stay as Edit → Color
//! Settings set them. A document drawn while another is in front draws through its own profiles
//! ([`doc_cms`]).

use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::cms::{self, ColorSettings, Intent, Model, Policy, ProofTarget};
use vectorcraft_color::recolor::Neutral;
use vectorcraft_color::swatch::InkColor;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::ColorMode;
use vectorcraft_doc::dimension::DimensionInk;
pub use vectorcraft_engine_art::{doc_cms, doc_profiles};
use vectorcraft_render::proof;

#[cfg(not(target_arch = "wasm32"))]
use super::EngineError;
use super::dimension::cmyk_ink;
use super::graph::each_kept_paint;
use super::{CommandSpec, Result, Session, always, bad, cmd, color_value, has_doc, switch_or, targets, text_param};

pub mod proof_file;

/// `Document.unknown` key under which files before format v3 kept the assigned profiles (migrated
/// to `Document::color_profiles` on load).
pub const PROFILES_KEY: &str = vectorcraft_doc::profiles::LEGACY_PROFILES_KEY;

/// English command warning and desktop message catalog key for an unmeasurable black point.
pub const CMYK_BPC_WARNING: &str =
    "CMYK colors were converted without black-point compensation because a profile's black point could not be measured.";

/// Whether prepared image samples are display sRGB or already use the document's working RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum ImageSampleSpace {
    Display,
    Raw,
}

impl ImageSampleSpace {
    pub(super) fn from_working(working: bool) -> Self {
        if working { Self::Raw } else { Self::Display }
    }

    pub(super) fn color(self, rgb: [f32; 3]) -> Color {
        match self {
            Self::Display => Color::from_display_rgb(rgb),
            Self::Raw => Color::rgb(rgb[0], rgb[1], rgb[2]),
        }
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "edit.colorSettings",
            "Color Settings…",
            ["Edit"],
            Some("Cmd+Shift+K"),
            "{rgb?: profile, cmyk?: profile (one installed in the operating system, as color.installedProfiles lists them, or built in: \"VectorCraft Generic CMYK (SWOP-like)\" (default), \"VectorCraft Coated CMYK (FOGRA51)\" and \"VectorCraft Uncoated CMYK (FOGRA52)\" (computed from Fogra's characterization data), \"Device CMYK (uncalibrated)\"), intent?: \"perceptual\"|\"relative\"|\"saturation\"|\"absolute\", bpc?: bool, rgbPolicy?: \"off\"|\"preserveEmbedded\"|\"convert\", cmykPolicy?: \"off\"|\"preserveEmbedded\"|\"convert\"|\"preserveNumbers\", askMismatchOpen?: bool, askMismatchPaste?: bool, askMissingOpen?: bool (all false by default)} set the working spaces, the color management policies and the Ask boxes → {rgb, cmyk, intent, bpc, rgbPolicy, cmykPolicy, askMismatchOpen, askMismatchPaste, askMissingOpen, profiles: [{name, kind, builtin, system: installed in the operating system}]}. With askMismatchOpen or askMissingOpen on, the desktop app's File › Open asks what to do when the profile of a document's color mode is not the working space, or it has none, and asks the same about the profile an image file embeds for its RGB or CMYK image (document.open takes the answer as profileChoice; it never asks); with askMismatchPaste on, Paste asks whether colors copied from a document with another profile keep their numbers or convert (edit.paste takes it as profileMismatch; see clipboard.profileMismatch). A policy decides what opening a document (document.open, file.newFromTemplate, file.revert) does with an RGB or CMYK profile it is tagged with that is not the working space: preserveEmbedded (default) keeps it; off and preserveNumbers take it off and keep the color numbers; convert converts the colors of that model into the working space with the intent and bpc and takes it off. The open reply's warnings name each profile taken off or converted and report skipped black-point compensation. A document a policy changed opens with unsaved changes. A raster image file opened, or used as a template, whose RGB or CMYK image embeds a profile other than the document's follows the policies as an embedded image does, and the document is not tagged with the image's profile. The policies also decide what embedding an RGB or CMYK image (file.place, clipboard.importImage, links.replaceEmbedded, links.embed) does with a profile its file embeds that is not the document's (see file.place). The desktop app and vectorcraft-cli keep them in `Color Settings.json` next to the preferences and use them again at the next start (not with VECTORCRAFT_NO_PREFS); saved settings naming a profile that is gone leave the defaults",
            always,
            color_settings
        ),
        cmd!(
            "color.loadProfile",
            "Load Color Profile…",
            [],
            None,
            "{path: .icc/.icm file of at most 32 MB} register an ICC profile (native only). When a file replaces a working profile, its color space must match that working space. The desktop app and vectorcraft-cli keep a copy of the file in the `Color Profiles` folder next to the preferences and register it again at every start (not with VECTORCRAFT_NO_PREFS, or in a confined `mcp --automation-*-root` server: there it lasts until the process ends) → {name, kind, remembered: whether a copy was kept}",
            always,
            load_profile
        ),
        cmd!(
            "color.removeProfile",
            "Remove Color Profile…",
            [],
            None,
            "{name} forget a profile color.loadProfile loaded, and the copy kept of it (built-in profiles, profiles installed in the operating system and the working spaces stay) → {removed: name}",
            always,
            remove_profile
        ),
        cmd!(
            query "color.installedProfiles",
            "Installed Color Profiles",
            [],
            None,
            "{kind?: \"rgb\"|\"cmyk\" (default both), rescan?: bool (default false: the folders are read again at most every 5 seconds; true: now, every file included)} the RGB and CMYK ICC profiles installed in the operating system, which the profile lists offer → {profiles: [{name, kind, path}], folders: [the folders read], warnings: [the folders and files that could not be read, and the limits on entries and files that were reached; files that are too large or hold no usable profile are left out without a warning]}; all empty in the web build and for automation that is confined to folders",
            always,
            installed_profiles
        ),
        cmd!(
            "edit.assignProfile",
            "Assign Profile…",
            ["Edit"],
            None,
            "{rgb?: profile|null, cmyk?: profile|null} tag the document with profiles (color numbers are kept; null: no profile, Don't Color Manage This Document, so colors show through the working space; the working space's name: that profile stays assigned when the working space changes). Colors then show and convert through the profiles assigned; the working spaces stay as edit.colorSettings set them → {rgb, cmyk}",
            has_doc,
            assign_profile
        ),
        cmd!(
            "object.convertDocumentColorMode",
            "Convert Document Color Mode",
            [],
            None,
            "{…as file.documentColorMode} same as file.documentColorMode: {mode: \"cmyk\"|\"rgb\", convert?: true, intent?, grays?} → {changed} (an alias kept for older scripts; the command palette leaves it out)",
            has_doc,
            convert_mode
        ),
        cmd!(
            query "color.convert",
            "Convert Color",
            [],
            None,
            "{color (#rrggbbaa and #rgba are refused), to: \"rgb\"|\"cmyk\"|\"gray\"|\"lab\"|\"oklch\", intent?} → {model, values, hex, lab: [L,a,b], outOfGamut, deltaE}; oklch values are [L (0..100 %), C, H (0..360°)] of the color's display sRGB (CSS Color 4 OKLCH: https://www.w3.org/TR/css-color-4/#specifying-oklab-oklch), with H 0 for a gray; a color outside sRGB (a Lab color, a CMYK color or an RGB color in a wider working RGB space) is clipped to sRGB first",
            always,
            convert_color
        ),
        cmd!(
            query "color.gamutCheck",
            "Gamut Warning",
            [],
            None,
            "{ids?|id?, colors?: [color] (#rrggbbaa and #rgba are refused)} colors that can't be printed in the document's assigned CMYK profile, else the working CMYK (selection, or the whole document when nothing is selected) → {checked, outOfGamut: [{hex, deltaE, count}]}",
            has_doc,
            gamut_check
        ),
        cmd!(
            query "view.proofSetup",
            "Proof Setup",
            ["View", "Proof Setup"],
            None,
            "{target?: \"workingCmyk\"|\"cmyk:<profile>\"|\"rgb:<profile>\"|\"legacyMacRgb\"|\"srgb\"|\"monitorRgb\"|\"protanopia\"|\"deuteranopia\"|\"tritanopia\" (cmyk: and rgb: name a CMYK or RGB profile that is built in, installed in the operating system or loaded with color.loadProfile, not one only an open document carries: the device to simulate), intent? (used while preserveNumbers is off), simulatePaper?: bool, preserveNumbers?: bool (Preserve CMYK or RGB Numbers: the colors' numbers in the document's space go to the device unchanged), simulateBlack?: bool (Simulate Black Ink: the device's black shows as the dark gray it prints; simulatePaper does this too; CMYK devices only, as simulatePaper), proof?: bool (also turn Proof Colors on)} → proof state",
            always,
            proof_setup
        ),
        cmd!(
            query "view.proofSetup.save",
            "Save Proof Setup…",
            [],
            None,
            "{path?: file | name?: a setup in the Proof Setups folder next to the preferences (at most 100 characters and no path characters; exactly one of the two), target?, intent?, simulatePaper?, preserveNumbers?, simulateBlack? (as view.proofSetup; default: the current proof setup's)} write a custom proof setup to a VectorCraft proof setup file (.vcproof, JSON) without changing the proof view. The target must be a device: workingCmyk, cmyk:<profile> or rgb:<profile> → {path, target, intent, simulatePaper, preserveNumbers, simulateBlack}",
            always,
            proof_file::save
        ),
        cmd!(
            query "view.proofSetup.load",
            "Load Proof Setup…",
            [],
            None,
            "{path?: file | name?: a setup in the Proof Setups folder (exactly one of the two)} read a proof setup file of at most 64 KiB that view.proofSetup.save wrote, make it the proof setup and turn Proof Colors on → {path} and the proof state. A file whose device names a profile that is not loaded, or that only an open document carries, is refused and nothing changes",
            always,
            proof_file::load
        ),
        cmd!(
            query "view.proofSetup.read",
            "Read Proof Setup",
            [],
            None,
            "{path?: file | name?: a setup in the Proof Setups folder (exactly one of the two)} the settings of a proof setup file, read as view.proofSetup.load reads it, without changing the proof view → {path, target, intent, simulatePaper, preserveNumbers, simulateBlack}",
            always,
            proof_file::read
        ),
        cmd!(
            query "view.proofSetup.list",
            "Saved Proof Setups",
            [],
            None,
            "{} the proof setup files in the Proof Setups folder next to the preferences, by name, at most 100 → {folder (null without the folder), setups: [{name, path}], truncated}",
            always,
            proof_file::list
        ),
        cmd!(query "view.proofColors", "Proof Colors", ["View"], None, "{on?: bool (default: toggle)} → proof state", always, |s, p| {
            toggle_view(s, p, "view.proofColors", |v, on| v.proof_colors = on.unwrap_or(!v.proof_colors))
        }),
        cmd!(
            query "view.overprintPreview",
            "Overprint Preview",
            ["View"],
            Some("Cmd+Alt+Shift+Y"),
            "{on?: bool (default: toggle)} → proof state",
            always,
            |s, p| toggle_view(s, p, "view.overprintPreview", |v, on| v.overprint = on.unwrap_or(!v.overprint))
        ),
        cmd!(
            query "view.separationsPreview",
            "Separations Preview",
            [],
            None,
            "{on?: bool (true shows every plate when the preview was off), \
             allPlates?: true (show every plate, those of inks found later included), \
             plates?: [names] (only these, whatever is found later), \
             toggle?: plate (hides it, or shows it when it is hidden; showing the last hidden plate is the same as allPlates), only?: plate, \
             soloToggle?: plate (only that plate, or every plate, as with allPlates, when it is the only one shown), \
             colorSinglePlate?: bool (one visible plate uses its ink color instead of grayscale), \
             readFiles?: bool (default true: the call reads every placed file and waits for it while the preview is on; \
             false: it reads none and knows only the plates of the document and of the placed files read already; \
             a plate name it does not know is an error)} \
             Separations Preview: show the chosen plates → {on, allPlates, colorSinglePlate, plates: [{name, spot, visible, rgb}], \
             incomplete?: true (when scanning every placed file, a file could not be read, exceeded nesting limits, \
             or had only its preview available after the scan; with readFiles false, also when a placed file has not been read yet)}",
            always,
            separations
        ),
        cmd!(
            query "color.samplePlate",
            "Sample Ink Coverage",
            [],
            None,
            "{x: document pt, y: document pt, plate: name from color.plates} read the composited coverage of a process or spot ink at this point \
             → {plate, percent, incomplete?: true (a placed file could not be read, exceeded nesting limits, \
             or had only its preview available after the scan)}",
            has_doc,
            sample_plate
        ),
        cmd!(
            query "color.plates",
            "Plates",
            [],
            None,
            "{} → {on, allPlates, colorSinglePlate, plates: [{name, spot, visible, rgb}], \
             incomplete?: true (a placed file could not be read, exceeded nesting limits, \
             or had only its preview available after the scan)}",
            always,
            |s, _| {
                let (plates, complete, _) = separation_plates(s, proof::PlacedFiles::Every);
                Ok(plates_json(&plates, !complete))
            }
        ),
        cmd!(
            "edit.colors.overprintBlack",
            "Overprint Black…",
            ["Edit", "Edit Colors"],
            None,
            "{remove?: false, percentage?: 0..100 (100), fill?: true, stroke?: true, includeCmyBlacks?: false, includeSpotBlacks?: false, ids?} make the black fills and/or strokes of the selection (or ids; groups: their contents; type: its characters; a grayscale or 1-bit image colorized by paint.setFill: its color, as a fill) overprint, or stop (remove). Black: K ≥ percentage with no C, M or Y (any with includeCmyBlacks), not linked to a spot swatch (unless includeSpotBlacks); a gradient is black when every stop is → {changed: objects}",
            has_doc,
            super::overprint::overprint_black
        ),
        cmd!(
            "swatch.setSpot",
            "Spot Color",
            [],
            None,
            "{name, spot?: true} make a swatch a spot colour (prints on its own plate; spot swatches are global) → {name, spot}",
            has_doc,
            set_spot
        ),
    ]
}

fn intent_param(p: &Value, cmd: &str) -> Result<Option<Intent>> {
    match text_param(p, "intent", cmd)? {
        None => Ok(None),
        Some(i) => Intent::parse(i).map(Some).ok_or_else(|| bad(cmd, format!("unknown intent `{i}`"))),
    }
}

/// The true or false `p` gives for `key`, or `None` when `p` leaves it out or gives null. Any other
/// value is an error, as [`switch_or`] reads it.
fn on_param(p: &Value, key: &str, cmd: &str) -> Result<Option<bool>> {
    if p.get(key).is_none_or(Value::is_null) {
        return Ok(None);
    }
    switch_or(p, key, false, cmd).map(Some)
}

/// The policy `p` gives for `key`, one of `allowed`, or `None` when `p` leaves it out.
fn policy_param(p: &Value, key: &str, allowed: &[Policy], cmd: &str) -> Result<Option<Policy>> {
    let Some(v) = text_param(p, key, cmd)? else { return Ok(None) };
    match Policy::parse(v).filter(|x| allowed.contains(x)) {
        Some(x) => Ok(Some(x)),
        None => {
            let ids: Vec<&str> = allowed.iter().map(Policy::id).collect();
            Err(bad(cmd, format!("`{key}` must be one of {}", ids.join(", "))))
        }
    }
}

fn settings_json(st: &ColorSettings) -> Value {
    json!({
        "rgb": st.rgb,
        "cmyk": st.cmyk,
        "intent": st.intent.id(),
        "bpc": st.bpc,
        "rgbPolicy": st.rgb_policy.id(),
        "cmykPolicy": st.cmyk_policy.id(),
        "askMismatchOpen": st.ask_mismatch_open,
        "askMismatchPaste": st.ask_mismatch_paste,
        "askMissingOpen": st.ask_missing_open,
        "profiles": cms::profiles().iter().map(|p| json!({"name": p.name, "kind": p.kind, "builtin": p.builtin, "system": p.system})).collect::<Vec<_>>(),
    })
}

/// Colour settings/proof changes don't edit the document, but the canvas must redraw: bump the
/// revisions (which never mark documents dirty).
fn touch_all(s: &mut Session) {
    for d in &mut s.docs {
        d.revision += 1;
    }
}

/// Record the color settings that the previews in the open documents were made with, before a change
/// of the settings or of a profile ([`super::place::document::note_previews`]).
fn note_open_previews(s: &Session) {
    s.docs.iter().for_each(|d| super::place::document::note_previews(&d.doc));
}

/// Make the active settings the working settings with the profiles the front document is assigned
/// in place of the working spaces (none, or no document open: the working spaces). The open
/// documents redraw when the active settings change.
pub(crate) fn use_front_profiles(s: &mut Session) {
    // Before an edit of an opened document gives it other colors.
    if let Some(d) = s.active() {
        super::place::document::note_previews(&d.doc);
    }
    let (rgb, cmyk) = s.active().map(|d| doc_profiles(&d.doc)).unwrap_or_default();
    if cms::use_document_profiles(rgb.as_deref(), cmyk.as_deref()) {
        touch_all(s);
    }
}

fn color_settings(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.colorSettings";
    let mut st = cms::working_settings();
    let before = st.clone();
    if let Some(v) = text_param(p, "rgb", C)? {
        st.rgb = cms::canonical_name(v).to_string();
    }
    if let Some(v) = text_param(p, "cmyk", C)? {
        st.cmyk = cms::canonical_name(v).to_string();
    }
    if let Some(i) = intent_param(p, C)? {
        st.intent = i;
    }
    st.bpc = switch_or(p, "bpc", st.bpc, C)?;
    if let Some(v) = policy_param(p, "rgbPolicy", &Policy::RGB, C)? {
        st.rgb_policy = v;
    }
    if let Some(v) = policy_param(p, "cmykPolicy", &Policy::CMYK, C)? {
        st.cmyk_policy = v;
    }
    st.ask_mismatch_open = switch_or(p, "askMismatchOpen", st.ask_mismatch_open, C)?;
    st.ask_mismatch_paste = switch_or(p, "askMismatchPaste", st.ask_mismatch_paste, C)?;
    st.ask_missing_open = switch_or(p, "askMissingOpen", st.ask_missing_open, C)?;
    // The settings outlive the document whose file carries the profile, and are saved by name.
    let mut chosen = [(&st.rgb, &before.rgb), (&st.cmyk, &before.cmyk)].into_iter().filter(|(now, was)| now != was).map(|(now, _)| now);
    if let Some(name) = chosen.find(|name| cms::profile_is_document_scoped(name)) {
        return Err(bad(C, format!("`{name}` is carried by an open document: load its file with color.loadProfile to use it as a working space")));
    }
    if st != before {
        note_open_previews(s);
        cms::set_active(&st).map_err(|e| bad(C, e.to_string()))?;
        // Saved for the next start when the app attached a settings file (#6335).
        s.store_color_settings(&st);
        use_front_profiles(s);
        touch_all(s);
    }
    Ok(settings_json(&st))
}

#[cfg(not(target_arch = "wasm32"))]
fn load_profile(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "color.loadProfile";
    let path = text_param(p, "path", C)?.ok_or_else(|| bad(C, "missing `path`"))?;
    crate::file_access::check_read(path).map_err(EngineError::Other)?;
    let bytes = crate::store::read_capped(std::path::Path::new(path), crate::store::MAX_PROFILE_FILE).map_err(|e| bad(C, format!("{path}: {e}")))?;
    note_open_previews(s);
    let working = cms::working_settings();
    let info = cms::register_icc_for_working_spaces(&bytes, &working).map_err(|e| bad(C, e.to_string()))?;
    // The bytes are kept, not the path: the file may move or go away.
    let remembered = s.store_profile(&info.name, &bytes);
    // A new file of a working space or of an assigned profile in use: the active settings still
    // hold the old one. A profile the front document is assigned, loaded after it was removed, is
    // in use again.
    let active = cms::active_settings();
    let (rgb, cmyk) = s.active().map(|d| doc_profiles(&d.doc)).unwrap_or_default();
    let front = [rgb, cmyk].iter().any(|n| n.as_deref() == Some(info.name.as_str()));
    if front || [&working.rgb, &working.cmyk, &active.rgb, &active.cmyk].contains(&&info.name) {
        cms::set_active(&working).map_err(|e| bad(C, e.to_string()))?;
        use_front_profiles(s);
        touch_all(s);
    } else if proof_targets(&info.name) {
        // A new file of the profile View → Proof Setup targets: redraw.
        touch_all(s);
    } else {
        // Documents behind the front one draw through their own profiles: those assigned it redraw.
        touch_assigned(s, &info.name);
    }
    Ok(json!({"name": info.name, "kind": info.kind, "remembered": remembered}))
}

/// Forget a profile `color.loadProfile` loaded, and the copy that is kept of it.
fn remove_profile(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "color.removeProfile";
    let name = text_param(p, "name", C)?.ok_or_else(|| bad(C, "missing `name`"))?;
    let info = cms::profiles().into_iter().find(|i| i.name == name).ok_or_else(|| bad(C, format!("no profile named `{name}`")))?;
    if info.builtin {
        return Err(bad(C, format!("`{name}` is a built-in profile and stays")));
    }
    if info.system {
        return Err(bad(C, format!("`{name}` is installed in the operating system: remove its file there")));
    }
    let working = cms::working_settings();
    if working.rgb == name || working.cmyk == name {
        return Err(bad(C, format!("`{name}` is a working space: choose another with edit.colorSettings first")));
    }
    note_open_previews(s);
    let active = cms::active_settings();
    if !cms::unregister_icc(&info.name) {
        return Err(bad(C, format!("no profile named `{name}`")));
    }
    s.unstore_profile(&info.name);
    // An assigned profile in use: the working space takes its place, as for any document assigned
    // a profile that is not available.
    if active.rgb == name || active.cmyk == name {
        use_front_profiles(s);
    }
    // The profile View → Proof Setup targets: redraw.
    if proof_targets(&info.name) {
        touch_all(s);
    }
    // Documents behind the front one draw through their own profiles: those assigned it redraw.
    touch_assigned(s, &info.name);
    Ok(json!({"removed": info.name}))
}

/// The installed profiles the profile lists offer (`color.installedProfiles`).
fn installed_profiles(_: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "color.installedProfiles";
    let kind = match text_param(p, "kind", C)? {
        None => None,
        Some("rgb") => Some(cms::ProfileKind::Rgb),
        Some("cmyk") => Some(cms::ProfileKind::Cmyk),
        Some(k) => return Err(bad(C, format!("`kind` must be \"rgb\" or \"cmyk\", not `{k}`"))),
    };
    // The profiles and warnings of one reading. A loaded profile keeps its name over an installed one.
    let (installed, warnings) = cms::installed::listing_and_warnings(switch_or(p, "rescan", false, C)?);
    let loaded: Vec<String> = cms::profiles().into_iter().filter(|o| !o.builtin && !o.system).map(|o| o.name).collect();
    let profiles: Vec<Value> = installed
        .iter()
        .filter(|i| kind.is_none_or(|k| i.kind == k) && !loaded.contains(&i.name))
        .map(|i| json!({"name": i.name, "kind": i.kind, "path": i.path.to_string_lossy()}))
        .collect();
    let folders: Vec<String> = cms::installed::folders().iter().map(|f| f.to_string_lossy().into_owned()).collect();
    Ok(json!({"profiles": profiles, "folders": folders, "warnings": warnings}))
}

/// Redraw the open documents assigned the profile `name`.
fn touch_assigned(s: &mut Session, name: &str) {
    for d in &mut s.docs {
        let (rgb, cmyk) = doc_profiles(&d.doc);
        if [rgb, cmyk].iter().any(|n| n.as_deref() == Some(name)) {
            d.revision += 1;
        }
    }
}

/// Whether View → Proof Setup targets the CMYK or RGB profile `name`.
fn proof_targets(name: &str) -> bool {
    matches!(proof::view().setup.target, ProofTarget::Cmyk(t) | ProofTarget::Rgb(t) if t == name)
}

#[cfg(target_arch = "wasm32")]
fn load_profile(_: &mut Session, _: &Value) -> Result<Value> {
    Err(bad("color.loadProfile", "loading profiles from disk isn't available in the browser"))
}

/// Handles on the carried profiles among `names`, so a document assigned a profile another
/// document brought in keeps its bytes after that document closes.
pub(super) fn carried_owners<'a>(names: impl IntoIterator<Item = Option<&'a str>>) -> Vec<cms::DocumentProfile> {
    names.into_iter().flatten().filter(|n| cms::profile_is_document_scoped(n)).filter_map(cms::carried_profile).collect()
}

fn assign_profile(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.assignProfile";
    let (mut rgb, mut cmyk) = doc_profiles(&s.doc()?.doc);
    let pick = |key: &str, cur: &mut Option<String>, kind: cms::ProfileKind| -> Result<bool> {
        match p.get(key) {
            None => Ok(false),
            Some(Value::Null) => Ok(cur.take().is_some()),
            Some(Value::String(n)) => {
                let Some(info) = cms::profile(n).filter(|k| k.kind == kind) else {
                    return Err(bad(C, format!("unknown {key} profile `{n}`")));
                };
                let changed = cur.as_deref() != Some(info.name.as_str());
                *cur = Some(info.name);
                Ok(changed)
            }
            Some(_) => Err(bad(C, format!("`{key}` must be a profile name or null"))),
        }
    };
    let changed = pick("rgb", &mut rgb, cms::ProfileKind::Rgb)? | pick("cmyk", &mut cmyk, cms::ProfileKind::Cmyk)?;
    // An installed profile is listed without its file being open: read it before anything changes.
    let chosen: Vec<_> = [("rgb", rgb.as_deref(), cms::ProfileKind::Rgb), ("cmyk", cmyk.as_deref(), cms::ProfileKind::Cmyk)]
        .into_iter()
        .filter(|(key, ..)| p.get(*key).is_some_and(Value::is_string))
        .filter_map(|(_, name, kind)| Some((name?, kind)))
        .collect();
    cms::validate_profiles(&chosen).map_err(|e| bad(C, e.to_string()))?;
    if changed {
        let profiles = vectorcraft_doc::ColorProfiles { rgb: rgb.clone(), cmyk: cmyk.clone() };
        let owners = carried_owners([rgb.as_deref(), cmyk.as_deref()]);
        s.edit("Assign Profile", |d, _| {
            d.color_profiles = profiles;
            d.profile_owners.extend(owners);
            Ok(())
        })?;
        // The document draws through its profiles now, and a Document Color Mode later in the same
        // batch converts through them. The working spaces stay as they are.
        use_front_profiles(s);
    }
    Ok(json!({"rgb": rgb, "cmyk": cmyk}))
}

/// How Document Color Mode converts neutral RGB greys (R = G = B) to CMYK (the `grays` param).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Grays {
    /// Through the CMYK profile like any colour: light grays in cyan, magenta and yellow only, darker
    /// grays in four inks, and a rich black.
    #[default]
    Profile,
    /// On the black plate only: K is the grey's ink percentage (as Convert to Grayscale and then
    /// to CMYK would give).
    Black,
}

impl Grays {
    /// The `grays` param of `cmd`: `"profile"` (default) or `"black"`.
    pub(crate) fn param(cmd: &str, p: &Value) -> Result<Self> {
        match text_param(p, "grays", cmd)?.map(str::to_ascii_lowercase).as_deref() {
            None | Some("profile") => Ok(Grays::Profile),
            Some("black") => Ok(Grays::Black),
            Some(g) => Err(bad(cmd, format!("grays must be \"profile\" or \"black\", not `{g}`"))),
        }
    }
}

/// File → Document Color Mode (`file.documentColorMode` and its alias
/// `object.convertDocumentColorMode`): set the mode and, unless `convert: false`, convert every
/// colour through the colour settings.
pub(crate) fn convert_mode(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "file.documentColorMode";
    let mode = match p.get("mode").and_then(Value::as_str).map(str::to_ascii_lowercase).as_deref() {
        Some("cmyk") => ColorMode::Cmyk,
        Some("rgb") => ColorMode::Rgb,
        _ => return Err(bad(C, "mode must be \"cmyk\" or \"rgb\"")),
    };
    let intent = intent_param(p, C)?;
    let grays = Grays::param(C, p)?;
    let convert = switch_or(p, "convert", true, C)?;
    // Choosing the mode the document already has (the checked menu item) is not an edit.
    if s.doc()?.doc.color_mode == mode {
        return Ok(json!({ "changed": 0 }));
    }
    let mut changed = 0usize;
    s.edit("Document Color Mode", |d, _| {
        changed = set_color_mode(d, mode, convert, intent, grays);
        Ok(())
    })?;
    if convert {
        if s.in_interaction() && s.batch_stash.is_none() {
            if let Some(it) = &mut s.doc_mut()?.interaction {
                it.deferred_color_mode = Some(DeferredColorMode { mode, intent, grays });
            }
        } else {
            let before = new_art_colors_before(s)?;
            convert_new_art_colors(s, mode, intent, grays)?;
            record_new_art_colors(s, before)?;
        }
    } else if s.batch_stash.is_some() || s.doc()?.undo_group.is_some() {
        let before = new_art_colors_before(s)?;
        record_new_art_colors(s, before)?;
    }
    Ok(json!({ "changed": changed }))
}

/// The validated conversion choices of the current tentative color-mode preview.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DeferredColorMode {
    mode: ColorMode,
    intent: Option<Intent>,
    grays: Grays,
}

/// Complete the deferred new-art conversion before the interaction becomes an Undo step.
pub(crate) fn commit_new_art_colors(s: &mut Session) -> Result<()> {
    let pending = s
        .doc()?
        .interaction
        .as_ref()
        .filter(|it| (it.preview.is_some() || !it.preview_commands.is_empty()) && it.color_mode_paints.is_none())
        .and_then(|it| it.deferred_color_mode);
    if let Some(DeferredColorMode { mode, intent, grays }) = pending {
        let before = new_art_colors_before(s)?;
        convert_new_art_colors(s, mode, intent, grays)?;
        record_new_art_colors(s, before)?;
    }
    Ok(())
}

/// Record new-art paints `before` and the session's current ones with the step just made (or the
/// interaction or undo group in progress), so Undo puts `before` back and Redo the current ones.
pub(super) fn record_new_art_colors(s: &mut Session, before: vectorcraft_tools::PaintDefaults) -> Result<()> {
    let after = s.paint.clone();
    if before != after || s.batch_stash.is_some() || s.doc()?.undo_group.is_some() {
        let st = s.doc_mut()?;
        if st.interaction.is_none() {
            // An edit that left the document as it was still makes the step that keeps these paints.
            st.record_unchanged_step();
        }
        let slot = if let Some(it) = &mut st.interaction {
            Some(&mut it.color_mode_paints)
        } else {
            st.history.undo.last_mut().map(|e| &mut e.color_mode_paints)
        };
        if let Some(slot) = slot {
            match slot {
                Some((_, end)) => *end = after,
                slot => *slot = Some((before, after)),
            }
        }
        if st.interaction.is_none() {
            if let Some(e) = st.history.undo.last_mut() {
                e.recost_paints();
            }
            st.trim_history();
        }
    }
    Ok(())
}

/// The new-art paints an undo step that starts now puts back: those at the start of the undo group
/// or interaction in progress, else the session's current ones.
pub(super) fn new_art_colors_before(s: &Session) -> Result<vectorcraft_tools::PaintDefaults> {
    let st = s.doc()?;
    Ok(st.undo_group.as_ref().map(|g| &g.paint).or_else(|| st.interaction.as_ref().map(|it| &it.paint)).cloned().unwrap_or_else(|| s.paint.clone()))
}

/// Convert the fill and stroke that new art takes, and the colors of its template appearance
/// (paints and effect colors), as [`set_color_mode`] converted the active document's art. The
/// command records their original values for Undo. Previews defer this until acceptance;
/// a batch converts immediately and restores the values itself when it fails.
fn convert_new_art_colors(s: &mut Session, mode: ColorMode, intent: Option<Intent>, grays: Grays) -> Result<()> {
    let d = &s.doc()?.doc;
    let bases = global_bases(d);
    let conv = mode_converter(mode, intent, grays);
    let mut f = |col: &Color, link: proof::Link, plated| mode_color(col, link, plated, &bases, &conv);
    for (fill, paint) in [(true, &mut s.paint.fill), (false, &mut s.paint.stroke)] {
        let before = paint.clone();
        map_paint_colors(paint, &mut f);
        if *paint != before {
            for kept in s.paint.patterns.kept_paints_mut(fill) {
                map_paint_colors(kept, &mut f);
            }
        }
    }
    let mut convert_template = |a: &mut vectorcraft_doc::Appearance| {
        for it in &mut a.items {
            let paint = match it {
                vectorcraft_doc::AppearanceItem::Fill(l) => &mut l.paint,
                vectorcraft_doc::AppearanceItem::Stroke(l) => &mut l.paint,
            };
            map_paint_colors(paint, &mut f);
        }
        map_effect_colors(a, &mut f);
    };
    if let Some(a) = &mut s.paint.appearance {
        let before = a.clone();
        convert_template(a);
        if *a != before {
            for kept in s.paint.patterns.kept_templates_mut() {
                convert_template(kept);
            }
        }
    }
    Ok(())
}

/// How Document Color Mode converts a color to `mode` through the color settings (`intent`,
/// default: theirs): Gray and Lab colors stay as they are; with `grays` on the black plate, an RGB
/// gray becomes K only in CMYK.
fn mode_converter(mode: ColorMode, intent: Option<Intent>, grays: Grays) -> impl Fn(&Color) -> Color {
    let c = cms::active();
    let intent = intent.unwrap_or(c.settings().intent);
    let model = if mode == ColorMode::Cmyk { Model::Cmyk } else { Model::Rgb };
    let k_only = model == Model::Cmyk && grays == Grays::Black;
    move |col: &Color| match col {
        Color::Gray { .. } | Color::Lab { .. } => *col,
        // Grey ink percentage, then K only (a Gray colour's CMYK).
        Color::Rgb { .. } if k_only && Neutral::of(col).is_some() => c.convert(&c.convert(col, Model::Gray, intent), Model::Cmyk, intent),
        _ => c.convert(col, model, intent),
    }
}

struct SwatchBase {
    ink: InkColor,
    spot: bool,
}

/// The name of each global swatch of `d`, the ink its links show, and whether it prints as a spot ink.
fn global_bases(d: &vectorcraft_doc::Document) -> BTreeMap<String, SwatchBase> {
    let mut first = BTreeMap::new();
    for w in d.swatches_iter() {
        // An ineligible first record still shadows a later global solid of the same name.
        first.entry(w.name.as_str()).or_insert(w);
    }
    first.into_values().filter_map(|w| Some((w.name.clone(), SwatchBase { ink: d.own_ink(w)?, spot: w.spot }))).collect()
}

/// The converted swatch tint, if it supplies the color. A spot stop with process plates has its own mix color.
fn converted_tint(link: proof::Link, plated: bool, bases: &BTreeMap<String, SwatchBase>) -> Option<Color> {
    let (name, tint) = link?;
    let base = bases.get(name)?;
    (tint < 1.0 && !(plated && base.spot)).then(|| base.ink.tinted(tint))
}

/// The color Document Color Mode gives `col` (swatch link `link`, `plated` for a stop with process plates): the tint of
/// its converted swatch ([`converted_tint`]), or else `conv` of the color itself ([`mode_converter`]).
fn mode_color(col: &Color, link: proof::Link, plated: bool, bases: &BTreeMap<String, SwatchBase>, conv: &dyn Fn(&Color) -> Color) -> Color {
    converted_tint(link, plated, bases).unwrap_or_else(|| conv(col))
}

/// Put `d` in color `mode` and, with `convert`, convert every color of its art (opacity masks,
/// effect colors and the series paints and label styles that graphs keep included), symbols,
/// graph designs, pattern tiles (the tile that pattern editing's Cancel puts back included),
/// graphic styles (their effects included), brushes (their art and a Hue Shift key color),
/// character and paragraph styles (their fill and stroke) and swatches through the color settings
/// (`intent`, default: theirs) → how many colors of the art (opacity masks, effect colors and
/// graphs' paints included), symbols, graph designs and pattern tiles changed; the colors of
/// graphic styles, brushes and text styles convert without being counted. Gray
/// colors stay Gray (they print on the black plate in either mode); RGB grays are colors like any
/// other and separate through the CMYK profile, unless `grays` puts them on the black plate
/// ([`mode_converter`]). Lab colors
/// (spot color definitions) are device independent and fit either mode. A tint of a global
/// swatch becomes the converted swatch's color at its tint. Document Color Mode and
/// `document.open {colorMode}` both convert this way.
pub(crate) fn set_color_mode(d: &mut vectorcraft_doc::Document, mode: ColorMode, convert: bool, intent: Option<Intent>, grays: Grays) -> usize {
    let initialize_dimension_inks = d.color_mode == ColorMode::Rgb && mode == ColorMode::Cmyk;
    d.color_mode = mode;
    if !convert {
        return 0;
    }
    let conv = mode_converter(mode, intent, grays);
    let changed = convert_colors(d, &conv, &|c| *c, initialize_dimension_inks);
    convert_style_colors(d, &conv);
    convert_normal_character_color(d, &conv);
    changed
}

/// Convert art and resources with `conv` and their RGB tint sources with `tint_rgb`.
/// Return the number of art colors changed.
fn convert_colors(
    d: &mut vectorcraft_doc::Document,
    conv: &dyn Fn(&Color) -> Color,
    tint_rgb: &dyn Fn(&Color) -> Color,
    initialize_dimension_inks: bool,
) -> usize {
    // The inks whose tints are mixed from an RGB color, which follows their converted CMYK color.
    let sourced: BTreeMap<String, Color> = if d.tint_sources.is_empty() {
        BTreeMap::new()
    } else {
        global_bases(d).into_iter().filter_map(|(name, base)| Some((name, base.ink.tints?))).collect()
    };
    for sw in d.swatches_iter_mut() {
        match &mut sw.paint {
            Paint::Solid { color, .. } => *color = conv(color),
            Paint::Gradient(g) => {
                for st in &mut g.gradient.stops {
                    st.color = conv(&st.color);
                }
                if let Some(freeform) = &mut g.freeform {
                    for point in &mut freeform.points {
                        point.color = conv(&point.color);
                    }
                }
            }
            _ => {}
        }
    }
    for (name, ink) in &sourced {
        d.set_tint_source(name, tint_rgb(ink));
    }
    // Tints use the converted swatch's color at their ink percentage.
    let bases = global_bases(d);
    let mut brushes = vectorcraft_brush::library(d);
    let brush_colors = brush_art_colors(&brushes);
    let changed = std::cell::Cell::new(0usize);
    let mut count = |col: &Color, link: proof::Link, plated| {
        let n = mode_color(col, link, plated, &bases, conv);
        if n != *col {
            changed.set(changed.get() + 1);
        }
        n
    };
    let patterns = d.patterns.iter_mut().chain(d.pattern_edit.iter_mut().filter_map(|e| e.original.as_mut()));
    for a in d
        .layers
        .iter_mut()
        .chain(d.symbols.iter_mut().map(|s| &mut s.art))
        .chain(d.graph_designs.iter_mut().map(|g| &mut g.art))
        .chain(patterns.flat_map(|p| &mut p.art))
    {
        map_art_colors(Arc::make_mut(a), &mut count, conv, &brush_colors, initialize_dimension_inks);
    }
    // The reply counts the colors of the document's art only, not those of the graphic styles and brushes.
    let in_art = changed.get();
    for g in &mut d.graphic_styles {
        for it in &mut g.appearance.items {
            let paint = match it {
                vectorcraft_doc::AppearanceItem::Fill(l) => &mut l.paint,
                vectorcraft_doc::AppearanceItem::Stroke(l) => &mut l.paint,
            };
            map_paint_colors(paint, &mut count);
        }
        map_effect_colors(&mut g.appearance, &mut count);
        map_stroke_brush_keys(&mut g.appearance, &mut count, &brush_colors);
    }
    // Convert each brush's art. A Hue Shift key color takes the converted color of the art color
    // it matches (a tint of a global swatch included), so the key still matches the converted art;
    // a key that matches no art color converts on its own.
    let in_styles = changed.get();
    let brush_metadata_changed = Cell::new(false);
    for b in &mut brushes {
        let old_key = match b.kind.colorization() {
            vectorcraft_brush::Colorization::HueShift { key } => Some(key),
            _ => None,
        };
        let mut new_key = None;
        for art in b.art_mut() {
            let inks_changed = map_art_colors(
                art,
                &mut |col: &Color, link: proof::Link, plated| {
                    let n = count(col, link, plated);
                    if new_key.is_none() && old_key.is_some_and(|k| matches_key(col, &k)) {
                        new_key = Some(n);
                    }
                    n
                },
                conv,
                &brush_colors,
                initialize_dimension_inks,
            );
            if inks_changed {
                brush_metadata_changed.set(true);
            }
        }
        let colorization = match &mut b.kind {
            vectorcraft_brush::BrushKind::Art(a) => Some(&mut a.colorization),
            vectorcraft_brush::BrushKind::Scatter(s) => Some(&mut s.colorization),
            vectorcraft_brush::BrushKind::Pattern(p) => Some(&mut p.colorization),
            vectorcraft_brush::BrushKind::Calligraphic(_) | vectorcraft_brush::BrushKind::Bristle(_) => None,
        };
        if let Some(vectorcraft_brush::Colorization::HueShift { key }) = colorization {
            let n = new_key.unwrap_or_else(|| conv(key));
            if n != *key {
                brush_metadata_changed.set(true);
            }
            *key = n;
        }
    }
    if brush_metadata_changed.get() || changed.get() > in_styles {
        vectorcraft_brush::store(d, &brushes);
    }
    // This pass sets the colors of linked tints in swatches and keeps spot mixes at their converted color.
    let mut tinted = |c: &mut Color, link: &mut Option<String>, tint: &mut f32| {
        if let Some(color) = converted_tint(link.as_deref().map(|name| (name, *tint)), false, &bases) {
            *c = color;
            true
        } else {
            false
        }
    };
    d.map_paints(&mut |p| {
        let mut p = matches!(p, Paint::Solid { .. } | Paint::Gradient(_)).then(|| p.clone())?;
        p.map_links_mixing(&mut tinted, &|stop| converted_tint(stop.swatch.as_deref().map(|name| (name, stop.tint)), true, &bases)).then_some(p)
    });
    // The gradient stops of these inks mix their tints from the same color.
    if !sourced.is_empty() {
        super::swatch::map_all_paints(d, &mut |p| {
            let mut p = matches!(p, Paint::Gradient(_)).then(|| p.clone())?;
            source_stops(&mut p, &bases).then_some(p)
        });
    }
    in_art
}

/// Give the gradient stops of `p` that are linked to one of `bases` the source of its tints
/// ([`InkColor::stop_source`]) → whether one changed. A tint that had a source takes the converted ink's
/// color at that tint, in a gradient swatch as in the art.
fn source_stops(p: &mut Paint, bases: &BTreeMap<String, SwatchBase>) -> bool {
    let Paint::Gradient(g) = p else { return false };
    let mut changed = false;
    for stop in &mut g.gradient.stops {
        let Some(base) = stop.swatch.as_ref().and_then(|name| bases.get(name)) else { continue };
        if stop.tints.is_some() && stop.tint < 1.0 && !(stop.plates.is_some() && base.spot) {
            let color = base.ink.tinted(stop.tint);
            changed |= stop.color != color;
            stop.color = color;
        }
        let source = base.ink.stop_source(stop);
        changed |= stop.tints != source;
        stop.tints = source;
    }
    changed
}

/// Apply the color management policies of Edit → Color Settings to `d`, a document being opened:
/// each RGB or CMYK profile it is tagged with that is not the working space of its model is kept
/// (Preserve Embedded Profiles), taken off with the color numbers kept (Off, Preserve Numbers), or
/// taken off after the colors of that model were converted from it into the working space with the
/// working intent (Convert to Working Space). A profile that is not available here is taken off
/// by Off and Preserve Numbers and kept by Convert to Working Space, which has nothing to convert
/// from. → a note for each profile, and whether `d` changed.
pub(crate) fn apply_open_policies(d: &mut vectorcraft_doc::Document) -> (Vec<String>, bool) {
    // Without a choice nothing can fail.
    apply_open_policies_choosing(d, None, None, &cms::working_settings()).unwrap_or_default()
}

/// What opening a file can ask about its profile (Edit › Color Settings' Ask When Opening boxes):
/// the profile of the document's color mode, or the one an image file embeds, differs from the
/// working space, or there is none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileIssue {
    /// Profile Mismatches: tagged with a profile other than the working space.
    Mismatch,
    /// Missing Profiles: not tagged with a profile.
    Missing,
}

impl ProfileIssue {
    pub fn id(self) -> &'static str {
        match self {
            ProfileIssue::Mismatch => "mismatch",
            ProfileIssue::Missing => "missing",
        }
    }
}

/// The answer to a [`ProfileQuestion`] (`document.open`'s `profileChoice`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileChoice {
    /// Mismatch: keep the profile (as Preserve Embedded Profiles).
    UseEmbedded,
    /// Mismatch: convert the colors of that model into the working space and take the profile off
    /// (as Convert to Working Space).
    Convert,
    /// Mismatch: take the profile off and keep the color numbers (as Off).
    Discard,
    /// Missing: leave the document untagged (it follows the working space).
    Leave,
    /// Missing: tag the document with the working space of its color mode.
    AssignWorking,
    /// Missing: tag the document with this profile.
    Assign(String),
}

impl ProfileChoice {
    /// The ids `profileChoice` takes.
    pub const IDS: [&'static str; 6] = ["useEmbedded", "convert", "discard", "leave", "assignWorking", "assign"];

    pub fn id(&self) -> &'static str {
        match self {
            ProfileChoice::UseEmbedded => "useEmbedded",
            ProfileChoice::Convert => "convert",
            ProfileChoice::Discard => "discard",
            ProfileChoice::Leave => "leave",
            ProfileChoice::AssignWorking => "assignWorking",
            ProfileChoice::Assign(_) => "assign",
        }
    }

    /// The question kind this choice answers.
    pub fn issue(&self) -> ProfileIssue {
        match self {
            ProfileChoice::UseEmbedded | ProfileChoice::Convert | ProfileChoice::Discard => ProfileIssue::Mismatch,
            _ => ProfileIssue::Missing,
        }
    }

    /// The policy a mismatch choice stands for; none for a missing choice.
    pub(crate) fn policy(&self) -> Option<Policy> {
        match self {
            ProfileChoice::UseEmbedded => Some(Policy::PreserveEmbedded),
            ProfileChoice::Convert => Some(Policy::Convert),
            ProfileChoice::Discard => Some(Policy::Off),
            _ => None,
        }
    }

    /// The choice `id` (`profile`, which only `assign` takes, for `assign`), or an error naming
    /// `cmd`.
    pub fn parse(id: &str, profile: Option<&str>, cmd: &str) -> Result<Self> {
        let key = "profileChoice";
        let choice = match id {
            "useEmbedded" => ProfileChoice::UseEmbedded,
            "convert" => ProfileChoice::Convert,
            "discard" => ProfileChoice::Discard,
            "leave" => ProfileChoice::Leave,
            "assignWorking" => ProfileChoice::AssignWorking,
            "assign" => match profile.filter(|p| !p.is_empty()) {
                Some(p) => ProfileChoice::Assign(cms::canonical_name(p).to_string()),
                None => {
                    let path = "assignProfile";
                    return Err(bad(cmd, format!("missing `{path}`")));
                }
            },
            _ => return Err(bad(cmd, format!("`{key}` must be one of {}", Self::IDS.join(", ")))),
        };
        // `assignProfile` goes with `assign` only.
        if profile.is_some() && !matches!(choice, ProfileChoice::Assign(_)) {
            let path = "assignProfile";
            return Err(bad(cmd, format!("`{path}` goes with `{key}`: \"assign\" only")));
        }
        Ok(choice)
    }

    /// `document.open`'s `profileChoice` and `assignProfile` in `p` (`None` when left out).
    pub(crate) fn param(p: &Value, cmd: &str) -> Result<Option<Self>> {
        let profile = text_param(p, "assignProfile", cmd)?;
        match text_param(p, "profileChoice", cmd)? {
            Some(id) => Self::parse(id, profile, cmd).map(Some),
            None if profile.is_some() => {
                let path = "profileChoice";
                Err(bad(cmd, format!("missing `{path}`")))
            }
            None => Ok(None),
        }
    }
}

/// The most characters of a profile's name a [`ProfileQuestion`] shows.
const MAX_SHOWN_PROFILE_NAME: usize = 120;

/// Profile name `name`, which a file gives, as a prompt shows it: on one line, without control
/// characters and marks that change the direction of text, and at most
/// [`MAX_SHOWN_PROFILE_NAME`] characters long.
fn shown_profile_name(name: &str) -> String {
    let mark =
        |c: &char| matches!(c, '\u{061C}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}');
    let mut shown = String::new();
    let mut count = 0_usize;
    for c in name.chars().filter(|c| !mark(c)) {
        let c = if c.is_control() || c.is_whitespace() { ' ' } else { c };
        // One space for a run of them, and none in front or at the limit.
        if c == ' ' && (count == MAX_SHOWN_PROFILE_NAME || shown.is_empty() || shown.ends_with(' ')) {
            continue;
        }
        if count == MAX_SHOWN_PROFILE_NAME {
            // The ellipsis takes the place of the last character.
            shown.pop();
            shown.truncate(shown.trim_end().len());
            shown.push('…');
            return shown;
        }
        shown.push(c);
        count += 1;
    }
    shown.truncate(shown.trim_end().len());
    if shown.is_empty() { "Untitled profile".into() } else { shown }
}

/// What opening a file could ask about its profile, with the working settings `st`: the profile of
/// a document's color mode ([`Self::of`]), or the one a raster image file embeds
/// (`ReadFile::question`). There is none about a profile that is the working space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileQuestion {
    pub issue: ProfileIssue,
    /// The model of the document's color mode, or of the image's colors.
    pub model: ColorMode,
    /// The name of the profile the document is tagged with or the image embeds, as a prompt shows it
    /// (none when it is missing).
    pub profile: Option<String>,
    /// The working space of that model.
    pub working: String,
    /// What the policy of that model does, the choice the prompt starts on.
    pub default: ProfileChoice,
}

impl ProfileQuestion {
    /// The question for document `d` under the working settings `st` (whether or not they ask it).
    pub fn of(d: &vectorcraft_doc::Document, st: &ColorSettings) -> Option<Self> {
        let (rgb, cmyk) = doc_profiles(d);
        let (tag, working) = match d.color_mode {
            ColorMode::Rgb => (rgb, &st.rgb),
            ColorMode::Cmyk => (cmyk, &st.cmyk),
        };
        if tag.as_deref() == Some(cms::canonical_name(working)) {
            return None;
        }
        Some(Self::about(d.color_mode, tag.as_deref(), st))
    }

    /// The question for colors of `model` in the profile named `profile`, which is not the working
    /// space of `st`, or in no profile.
    pub(crate) fn about(model: ColorMode, profile: Option<&str>, st: &ColorSettings) -> Self {
        let (working, policy) = match model {
            ColorMode::Rgb => (cms::canonical_name(&st.rgb).to_string(), st.rgb_policy),
            ColorMode::Cmyk => (cms::canonical_name(&st.cmyk).to_string(), st.cmyk_policy),
        };
        let (issue, default) = match profile {
            Some(_) => (
                ProfileIssue::Mismatch,
                match policy {
                    Policy::PreserveEmbedded => ProfileChoice::UseEmbedded,
                    Policy::Convert => ProfileChoice::Convert,
                    Policy::Off | Policy::PreserveNumbers => ProfileChoice::Discard,
                },
            ),
            // VectorCraft's own rule: Convert to Working Space starts on assigning the working
            // space, the other policies on leaving the document as it is.
            None => (ProfileIssue::Missing, if policy == Policy::Convert { ProfileChoice::AssignWorking } else { ProfileChoice::Leave }),
        };
        Self { issue, model, profile: profile.map(shown_profile_name), working, default }
    }

    /// Do the settings `st` ask it (the Ask When Opening box of its kind is on)?
    pub fn asked(&self, st: &ColorSettings) -> bool {
        match self.issue {
            ProfileIssue::Mismatch => st.ask_mismatch_open,
            ProfileIssue::Missing => st.ask_missing_open,
        }
    }

    /// The model's name as the UI shows it ("RGB", "CMYK").
    pub fn model_label(&self) -> &'static str {
        match self.model {
            ColorMode::Rgb => "RGB",
            ColorMode::Cmyk => "CMYK",
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "issue": self.issue.id(),
            "model": self.model_label().to_ascii_lowercase(),
            "profile": self.profile,
            "working": self.working,
            "default": self.default.id(),
        })
    }
}

/// [`apply_open_policies`] with the answer `choice` to `question`, the one the file opens with: a
/// mismatch choice takes the place of the policy of the question's model, and a missing choice tags
/// the document after the policies ran. A choice for the other kind of question, or without a
/// question, is not used. → as [`apply_open_policies`]; an error when the profile to assign is not a
/// profile of that model. `working` is the settings snapshot the question is built from and the
/// policies are read from.
pub(crate) fn apply_open_policies_choosing(
    d: &mut vectorcraft_doc::Document,
    question: Option<&ProfileQuestion>,
    choice: Option<&ProfileChoice>,
    working: &ColorSettings,
) -> Result<(Vec<String>, bool)> {
    let choice = choice.filter(|c| question.is_some_and(|q| q.issue == c.issue()));
    // A mismatch answer stands in for the policy of the question's model.
    let chosen = |model: ColorMode, policy: Policy| -> (Policy, bool) {
        let answer = choice.filter(|_| question.is_some_and(|q| q.model == model)).and_then(ProfileChoice::policy);
        (answer.unwrap_or(policy), answer.is_some())
    };
    let (rgb_policy, rgb_chosen) = chosen(ColorMode::Rgb, working.rgb_policy);
    let (cmyk_policy, cmyk_chosen) = chosen(ColorMode::Cmyk, working.cmyk_policy);
    // The profile a missing answer assigns, checked before anything changes.
    let assign = match (choice, question) {
        (Some(ProfileChoice::AssignWorking), Some(q)) => Some(q.working.clone()),
        (Some(ProfileChoice::Assign(name)), Some(q)) => {
            let kind = if q.model == ColorMode::Rgb { cms::ProfileKind::Rgb } else { cms::ProfileKind::Cmyk };
            let (key, n) = (q.model_label().to_ascii_lowercase(), name);
            let info = cms::profile(name).filter(|p| p.kind == kind).ok_or_else(|| bad("document.open", format!("unknown {key} profile `{n}`")))?;
            // An installed profile is listed without its file being open.
            cms::validate_profile(&info.name, kind).map_err(|e| bad("document.open", e.to_string()))?;
            Some(info.name)
        }
        _ => None,
    };
    let (rgb, cmyk) = doc_profiles(d);
    let mut notes = Vec::new();
    // What each model's policy does with its profile: `None` keeps it; `Some` takes it off, after
    // converting the colors from the profile it holds. `by_choice`: the prompt's answer decided.
    let mut decide =
        |label: &str, tag: Option<String>, working: &str, policy: Policy, by_choice: bool, kind: cms::ProfileKind| -> Option<Option<String>> {
            let tag = tag.filter(|t| t != working)?;
            match policy {
                Policy::PreserveEmbedded => None,
                Policy::Off | Policy::PreserveNumbers if by_choice => {
                    notes.push(format!("the {label} profile “{tag}” the file is tagged with was discarded, as chosen when it was opened"));
                    Some(None)
                }
                Policy::Off | Policy::PreserveNumbers => {
                    notes.push(format!(
                        "the {label} profile “{tag}” the file is tagged with was not used: Color Settings' {label} policy is {}",
                        policy.label()
                    ));
                    Some(None)
                }
                // The profile's file is read here, as the conversion below needs it.
                Policy::Convert if cms::validate_profile(&tag, kind).is_ok() => {
                    notes.push(format!(
                        "the {label} colors were converted from the profile “{tag}” the file is tagged with into the working space “{working}”"
                    ));
                    Some(Some(tag))
                }
                Policy::Convert => {
                    notes.push(format!("the {label} profile “{tag}” the file is tagged with is not available, so its colors were not converted"));
                    None
                }
            }
        };
    let rgb_do = decide("RGB", rgb, &working.rgb, rgb_policy, rgb_chosen, cms::ProfileKind::Rgb);
    let cmyk_do = decide("CMYK", cmyk, &working.cmyk, cmyk_policy, cmyk_chosen, cms::ProfileKind::Cmyk);
    let mut changed = false;
    if let (Some(name), Some(q)) = (assign, question) {
        let label = q.model_label();
        notes.push(format!("the document was assigned the {label} profile “{name}”, as chosen when it was opened"));
        d.profile_owners.extend(carried_owners([Some(name.as_str())]));
        match q.model {
            ColorMode::Rgb => d.color_profiles.rgb = Some(name),
            ColorMode::Cmyk => d.color_profiles.cmyk = Some(name),
        }
        changed = true;
    }
    if rgb_do.is_none() && cmyk_do.is_none() {
        return Ok((notes, changed));
    }
    let (from_rgb, from_cmyk) = (rgb_do.clone().flatten(), cmyk_do.clone().flatten());
    if from_rgb.is_some() || from_cmyk.is_some() {
        let source = cms::for_document(from_rgb.as_deref(), from_cmyk.as_deref());
        let dest = cms::working();
        let intent = working.intent;
        let (rgb_on, cmyk_on) = (from_rgb.is_some(), from_cmyk.is_some());
        let bpc_skipped = Cell::new(false);
        let conv = |c: &Color| match c {
            Color::Rgb { .. } if rgb_on => source.convert_into(&dest, c, intent),
            Color::Cmyk { .. } if cmyk_on => convert_profile_inks(&source, &dest, c, intent, &bpc_skipped),
            _ => *c,
        };
        convert_colors(d, &conv, &conv, false);
        convert_setting_colors(d, &conv);
        if bpc_skipped.get() {
            notes.push(CMYK_BPC_WARNING.into());
        }
    }
    if rgb_do.is_some() {
        d.color_profiles.rgb = None;
    }
    if cmyk_do.is_some() {
        d.color_profiles.cmyk = None;
    }
    Ok((notes, true))
}

/// The colors of `d`'s art and resources ([`convert_colors`]) and of its character and paragraph
/// styles, converted with `conv`; not its artboards' backgrounds or Document Setup's colors.
pub(crate) fn convert_art_and_style_colors(
    d: &mut vectorcraft_doc::Document,
    conv: &dyn Fn(&Color) -> Color,
    tint_rgb: &dyn Fn(&Color) -> Color,
    initialize_dimension_inks: bool,
) {
    convert_colors(d, conv, tint_rgb, initialize_dimension_inks);
    convert_style_colors(d, conv);
}

/// The objects `nodes` placed from the file read as `src`, and the resources of `src` (the
/// swatches, symbols, patterns and brushes placement brings along, `place::adopt`), with their
/// RGB colors in CMYK when `d`, the document they go into, is in CMYK mode, as a paste brings them
/// ([`paste_profiles`]). A tint of a global swatch is the converted swatch's color at its tint.
/// Nothing changes in an RGB `d`. The layers of `src` are left as they are.
pub(crate) fn place_colors(d: &vectorcraft_doc::Document, src: &mut vectorcraft_doc::Document, nodes: &mut [vectorcraft_doc::Node]) {
    let Some(store) = super::paint::StoreIn::document(d) else { return };
    let conv = |c: &Color| super::paint::stored_color(Some(&store), *c);
    let original_brushes = vectorcraft_brush::library(src);
    let layers = std::mem::take(&mut src.layers);
    convert_art_and_style_colors(src, &conv, &|c| *c, true);
    src.layers = layers;
    let bases = global_bases(src);
    let brush_colors = brush_art_colors(&original_brushes);
    for n in nodes {
        map_art_colors(n, &mut |c, link, plated| mode_color(c, link, plated, &bases, &conv), &conv, &brush_colors, true);
    }
}

/// The RGB and CMYK profiles the colors of `d` show through, by name: those it is assigned, else
/// the working spaces. An assigned profile that can't be used (removed since) is the working
/// space, as the document draws through it ([`cms::for_document`]).
pub(crate) fn effective_profiles(d: &vectorcraft_doc::Document) -> [String; 2] {
    let working = cms::working_settings();
    let (rgb, cmyk) = doc_profiles(d);
    let available = |name: Option<String>, kind: cms::ProfileKind| name.filter(|n| cms::validate_profile(n, kind).is_ok());
    [
        available(rgb, cms::ProfileKind::Rgb).unwrap_or_else(|| cms::canonical_name(&working.rgb).to_string()),
        available(cmyk, cms::ProfileKind::Cmyk).unwrap_or_else(|| cms::canonical_name(&working.cmyk).to_string()),
    ]
}

/// What Paste does with the colors of a model when the document they were copied from showed them
/// through another profile than the document they go into (`profileMismatch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteProfile {
    /// The colors keep their numbers.
    PreserveNumbers,
    /// The colors convert from the source profile into the destination's, which keeps their
    /// appearance.
    Convert,
}

impl PasteProfile {
    pub fn id(self) -> &'static str {
        match self {
            PasteProfile::PreserveNumbers => "preserveNumbers",
            PasteProfile::Convert => "convert",
        }
    }

    /// What a model's policy does to pasted colors (VectorCraft's own mapping): Convert to Working
    /// Space converts them, the other policies keep their numbers.
    pub fn of(policy: Policy) -> Self {
        if policy == Policy::Convert { PasteProfile::Convert } else { PasteProfile::PreserveNumbers }
    }

    /// The `profileMismatch` param of paste command `cmd` (`None` when left out): one choice for
    /// both models, or `{rgb?, cmyk?}` with a choice for each (a model left out follows its policy).
    pub(crate) fn param(p: &Value, cmd: &str) -> Result<Option<PasteChoice>> {
        let key = "profileMismatch";
        let refuse = || bad(cmd, format!("`{key}` must be one of {}", "preserveNumbers, convert, {rgb?, cmyk?} of those"));
        let one = |v: &Value| match v.as_str() {
            Some("preserveNumbers") => Ok(PasteProfile::PreserveNumbers),
            Some("convert") => Ok(PasteProfile::Convert),
            _ => Err(refuse()),
        };
        match p.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Object(o)) => {
                if o.keys().any(|k| k != "rgb" && k != "cmyk") {
                    return Err(refuse());
                }
                let model = |m: &str| o.get(m).map(one).transpose();
                Ok(Some(PasteChoice { rgb: model("rgb")?, cmyk: model("cmyk")? }))
            }
            Some(v) => {
                let c = one(v)?;
                Ok(Some(PasteChoice { rgb: Some(c), cmyk: Some(c) }))
            }
        }
    }
}

/// What Paste does with the mismatched colors of each model (`profileMismatch`); a model without a
/// choice follows its policy ([`PasteProfile::of`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PasteChoice {
    pub rgb: Option<PasteProfile>,
    pub cmyk: Option<PasteProfile>,
}

impl PasteChoice {
    /// The choice for the colors of `model`, if any.
    pub fn of(&self, model: ColorMode) -> Option<PasteProfile> {
        match model {
            ColorMode::Rgb => self.rgb,
            ColorMode::Cmyk => self.cmyk,
        }
    }
}

/// A model whose colors a paste brings from another profile than the destination's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasteMismatch {
    pub model: ColorMode,
    /// The profile the colors showed through where they were copied.
    pub from: String,
    /// The profile they show through in the document they go into.
    pub to: String,
    /// What the model's policy does with them; Preserve Numbers when they can't convert.
    pub default: PasteProfile,
    /// Both profiles are available, so the colors can convert; otherwise they keep their numbers
    /// whatever the choice.
    pub convertible: bool,
}

impl PasteMismatch {
    pub fn to_json(&self) -> Value {
        let model = if self.model == ColorMode::Rgb { "rgb" } else { "cmyk" };
        json!({ "model": model, "clipboard": self.from, "document": self.to, "default": self.default.id(), "convertible": self.convertible })
    }
}

/// The models whose colors pasting `clip` into `d` brings from another profile: RGB, CMYK or both,
/// each only when the copied objects or the resources they carry hold a color of that model. The
/// background colors of copied artboards count only with `boards` (Paste on All Artboards doesn't
/// paste the artboards).
pub(crate) fn paste_mismatches(clip: &super::clipboard::Clipboard, d: &vectorcraft_doc::Document, boards: bool) -> Vec<PasteMismatch> {
    let Some([from_rgb, from_cmyk]) = &clip.source_profiles else { return vec![] };
    let [to_rgb, to_cmyk] = effective_profiles(d);
    let working = cms::working_settings();
    let mut out: Vec<PasteMismatch> =
        [(ColorMode::Rgb, from_rgb, to_rgb, working.rgb_policy), (ColorMode::Cmyk, from_cmyk, to_cmyk, working.cmyk_policy)]
            .into_iter()
            .filter(|(_, from, to, _)| cms::canonical_name(from) != cms::canonical_name(to))
            .map(|(model, from, to, policy)| {
                let kind = if model == ColorMode::Rgb { cms::ProfileKind::Rgb } else { cms::ProfileKind::Cmyk };
                // Both profiles must be here to convert between them.
                let here = |name: &str| cms::profile(name).is_some_and(|p| p.kind == kind);
                let convertible = here(from) && here(&to);
                let default = if convertible { PasteProfile::of(policy) } else { PasteProfile::PreserveNumbers };
                PasteMismatch { model, from: from.clone(), to, default, convertible }
            })
            .collect();
    if out.is_empty() {
        return out;
    }
    // Without the artboards when their backgrounds don't paste.
    let without_boards;
    let clip = if !boards && !clip.artboards.is_empty() {
        without_boards = super::clipboard::Clipboard { artboards: vec![], ..clip.clone() };
        &without_boards
    } else {
        clip
    };
    // Which models the pasted colors use.
    let seen = std::cell::Cell::new((false, false));
    let scan = |c: &Color| {
        let (rgb, cmyk) = seen.get();
        seen.set((rgb || matches!(c, Color::Rgb { .. }), cmyk || matches!(c, Color::Cmyk { .. })));
        *c
    };
    let _ = clip.with_colors(&scan, &scan, false);
    let (rgb, cmyk) = seen.get();
    out.retain(|m| if m.model == ColorMode::Rgb { rgb } else { cmyk });
    out
}

/// The clipboard `clip` as pasting it into `d` brings it: for each mismatched model
/// ([`paste_mismatches`]), its colors keep their numbers or convert from the source profile into
/// the destination's with the working intent, as `choice` says for that model (default: the
/// model's policy, [`PasteProfile::of`]). A source or destination profile that is not available
/// keeps the numbers. `boards`: as [`paste_mismatches`]. Unless `same_doc` (the objects go back
/// into the document they were copied from), a CMYK `d` then takes their RGB colors in CMYK through
/// its own color settings ([`super::paint::stored_color`]), as a paint command stores an RGB color
/// there, whatever `choice` kept or converted and also without source profiles; Gray, Lab, CMYK
/// and spot definitions in Lab keep their models. The mismatch lines report the profile step only.
/// → the converted clipboard (`None` when nothing converts; its resources paste as another
/// document's) and a line for each mismatched model
/// (`{model, clipboard, document, choice, blackPointCompensationSkipped?}`).
pub(crate) fn paste_profiles(
    clip: &super::clipboard::Clipboard,
    d: &vectorcraft_doc::Document,
    choice: Option<PasteChoice>,
    boards: bool,
    same_doc: bool,
) -> (Option<super::clipboard::Clipboard>, Vec<Value>) {
    let mismatches = paste_mismatches(clip, d, boards);
    let mut report = Vec::new();
    let (mut rgb_on, mut cmyk_on) = (false, false);
    for m in &mismatches {
        let picked = if m.convertible { choice.and_then(|c| c.of(m.model)).unwrap_or(m.default) } else { PasteProfile::PreserveNumbers };
        if picked == PasteProfile::Convert {
            match m.model {
                ColorMode::Rgb => rgb_on = true,
                ColorMode::Cmyk => cmyk_on = true,
            }
        }
        let mut line = m.to_json();
        if let Some(o) = line.as_object_mut() {
            o.remove("default");
            o.remove("convertible");
            o.insert("choice".into(), json!(picked.id()));
        }
        report.push(line);
    }
    // Into another document in CMYK mode, RGB colors become CMYK as a paint command stores them.
    let store = if same_doc { None } else { super::paint::StoreIn::document(d) };
    if !rgb_on && !cmyk_on && store.is_none() {
        return (None, report);
    }
    let source = clip.source_profiles.as_ref().map(|[from_rgb, from_cmyk]| cms::for_document(Some(from_rgb), Some(from_cmyk)));
    let dest = doc_cms(d);
    let intent = cms::working_settings().intent;
    let bpc_skipped = Cell::new(false);
    let tint_rgb = |c: &Color| source.as_ref().filter(|_| rgb_on).map_or(*c, |from| from.convert_into(&dest, c, intent));
    let conv = |c: &Color| {
        let c = match (c, &source) {
            (Color::Rgb { .. }, _) => tint_rgb(c),
            (Color::Cmyk { .. }, Some(from)) if cmyk_on => convert_profile_inks(from, &dest, c, intent, &bpc_skipped),
            _ => *c,
        };
        super::paint::stored_color(store.as_ref(), c)
    };
    let mut converted = clip.with_colors(&conv, &tint_rgb, store.is_some());
    if bpc_skipped.get()
        && let Some(line) = report.iter_mut().find(|line| line["model"] == "cmyk")
    {
        line["blackPointCompensationSkipped"] = json!(true);
    }
    // Converted colors are not the source document's own: its resources of the same names are
    // compared with them, as another document's are.
    converted.colors_converted = true;
    (Some(converted), report)
}

fn convert_profile_inks(source: &cms::Cms, dest: &cms::Cms, color: &Color, intent: Intent, bpc_skipped: &Cell<bool>) -> Color {
    let (converted, skipped) = source.convert_into_with_status(dest, color, intent);
    bpc_skipped.set(bpc_skipped.get() || skipped);
    converted
}

/// The colors of `d` outside its art that [`convert_colors`] leaves, converted with `conv`: each
/// artboard's background, the transparency grid and simulated paper colors of Document Setup, and
/// the fill and stroke of the character and paragraph styles.
fn convert_setting_colors(d: &mut vectorcraft_doc::Document, conv: &dyn Fn(&Color) -> Color) {
    for c in d.artboards.iter_mut().filter_map(|a| a.color.as_mut()) {
        *c = conv(c);
    }
    for c in &mut d.setup.grid_colors {
        *c = conv(c);
    }
    convert_style_colors(d, conv);
    convert_normal_character_color(d, conv);
}

/// Convert the document's implicit Normal Character Style color only for whole-document conversions.
/// A clipboard's stand-in document has its own default, which is not a color carried by copied art.
fn convert_normal_character_color(d: &mut vectorcraft_doc::Document, conv: &dyn Fn(&Color) -> Color) {
    let normal = conv(&d.normal_char_default_color.unwrap_or(Color::BLACK));
    d.normal_char_default_color = (normal != Color::BLACK).then_some(normal);
}

/// The fill and stroke colors of `d`'s character and paragraph styles, converted with `conv`.
fn convert_style_colors(d: &mut vectorcraft_doc::Document, conv: &dyn Fn(&Color) -> Color) {
    // A tint of a global swatch is the converted swatch's color at its tint, which
    // [`convert_colors`] already gave it.
    let bases = global_bases(d);
    let mut f = |c: &Color, link: proof::Link, plated| mode_color(c, link, plated, &bases, conv);
    for styles in [&mut d.char_styles, &mut d.para_styles] {
        if !styles.iter().any(|s| [&s.attrs, &s.char_attrs].iter().any(|m| m.contains_key("fill") || m.contains_key("stroke"))) {
            continue;
        }
        for attrs in styles.iter_mut().flat_map(|def| [&mut def.attrs, &mut def.char_attrs]) {
            for key in ["fill", "stroke"] {
                let Some(value) = attrs.get_mut(key) else { continue };
                let Ok(mut paint) = serde_json::from_value::<Paint>(value.clone()) else { continue };
                map_paint_colors(&mut paint, &mut f);
                source_stops(&mut paint, &bases);
                if let Ok(v) = serde_json::to_value(&paint) {
                    *value = v;
                }
            }
        }
    }
}

/// Original brush-art colors and their swatch links, used to convert matching per-stroke keys.
type BrushColors = BTreeMap<String, Vec<BrushColor>>;

struct BrushColor {
    color: Color,
    link: Option<(String, f32)>,
    plated: bool,
}

fn brush_art_colors(brushes: &[vectorcraft_brush::Brush]) -> BrushColors {
    let mut by_name = BTreeMap::new();
    for mut brush in brushes.iter().cloned() {
        let mut colors = Vec::new();
        for art in brush.art_mut() {
            map_art_colors(
                art,
                &mut |c, link, plated| {
                    colors.push(BrushColor { color: *c, link: link.map(|(name, tint)| (name.to_owned(), tint)), plated });
                    *c
                },
                &|c| *c,
                &BrushColors::new(),
                false,
            );
        }
        by_name.entry(brush.name).or_insert(colors);
    }
    by_name
}

type ColorMap<'a> = dyn FnMut(&Color, proof::Link<'_>, bool) -> Color + 'a;

/// [`vectorcraft_doc::inks::map_node_inks`] over `n`'s subtree, then [`map_more_colors`]. Dimension recipes
/// use `convert_ink` so their stored colors do not count as drawn colors or match brush keys.
/// Returns whether any saved dimension inks changed.
fn map_art_colors(
    n: &mut vectorcraft_doc::Node,
    f: &mut ColorMap<'_>,
    convert_ink: &dyn Fn(&Color) -> Color,
    brush_colors: &BrushColors,
    initialize_dimension_inks: bool,
) -> bool {
    vectorcraft_doc::inks::map_node_inks(n, &mut |c, link, plates| f(c, link, plates.is_some()));
    map_more_colors(n, f, convert_ink, brush_colors, initialize_dimension_inks)
}

/// Map effect colors, stroke brush keys, graph paints and label styles, and opacity mask art in
/// `n`'s subtree with `f`. Map the saved dimension inks with `convert_ink` and report whether they changed.
fn map_more_colors(
    n: &mut vectorcraft_doc::Node,
    f: &mut ColorMap<'_>,
    convert_ink: &dyn Fn(&Color) -> Color,
    brush_colors: &BrushColors,
    initialize_dimension_inks: bool,
) -> bool {
    map_effect_colors(&mut n.appearance, f);
    map_stroke_brush_keys(&mut n.appearance, f, brush_colors);
    let mut inks_changed = false;
    if let Some(e) = n.extras_if_any() {
        if let Some(g) = e.graph.as_deref_mut() {
            map_graph_colors(g, f);
        }
        if let Some(d) = e.dimension.as_deref_mut() {
            let inks = &mut d.inks;
            for (ink, option) in
                [(&mut inks.line, d.options.line_color), (&mut inks.extension, d.options.extension_color), (&mut inks.text, d.options.text_color)]
            {
                let original = ink.filter(|kept| cmyk_ink(kept.color)).or_else(|| {
                    (initialize_dimension_inks && option != [0, 0, 0])
                        .then_some(DimensionInk { option, color: Color::rgb8(option[0], option[1], option[2]) })
                });
                let converted = original.and_then(|mut kept| {
                    kept.color = convert_ink(&kept.color);
                    cmyk_ink(kept.color).then_some(kept)
                });
                inks_changed |= converted != *ink;
                *ink = converted;
            }
        }
        if let Some(mask) = e.mask.as_deref_mut() {
            inks_changed |= map_art_colors(Arc::make_mut(&mut mask.art), f, convert_ink, brush_colors, initialize_dimension_inks);
        }
    }
    if let Some(ch) = n.children_mut() {
        for c in ch.iter_mut().filter(|c| !c.is_ruler_guide()) {
            inks_changed |= map_more_colors(Arc::make_mut(c), f, convert_ink, brush_colors, initialize_dimension_inks);
        }
    }
    inks_changed
}

/// `f` applied to the Hue Shift key color of each stroke's own brush settings in appearance `a`
/// (Options of Selected Object, `colorization.key` of [`StrokeLayer::brush_options`]). A key
/// matching the stroke's brush art takes that art's converted color, including linked tints;
/// unmatched keys convert independently, and unreadable keys stay as they are.
///
/// [`StrokeLayer::brush_options`]: vectorcraft_doc::StrokeLayer::brush_options
fn map_stroke_brush_keys(a: &mut vectorcraft_doc::Appearance, f: &mut ColorMap<'_>, brush_colors: &BrushColors) {
    for it in &mut a.items {
        let vectorcraft_doc::AppearanceItem::Stroke(st) = it else { continue };
        let Some(c) = st.brush_options.get_mut("colorization").and_then(Value::as_object_mut) else { continue };
        let Some(key) = c.get("key").and_then(|k| serde_json::from_value::<Color>(k.clone()).ok()) else { continue };
        let n = st.brush.as_ref().and_then(|name| brush_colors.get(name)).and_then(|colors| colors.iter().find(|old| matches_key(&old.color, &key)));
        let n = match n {
            Some(old) => f(&old.color, old.link.as_ref().map(|(name, tint)| (name.as_str(), *tint)), old.plated),
            None => f(&key, None, false),
        };
        if n != key {
            c.insert("key".into(), json!(n));
        }
    }
}

/// Whether art color `c` is the Hue Shift key color `key`, with the tolerance the brush's
/// colorization matches it with.
fn matches_key(c: &Color, key: &Color) -> bool {
    c.to_rgb().iter().zip(key.to_rgb()).map(|(a, b)| (a - b).abs()).sum::<f32>() < 0.02
}

/// `f` applied to the `color` of each effect in appearance `a` (the object's effects and those of
/// each fill and stroke) that has one ([`super::params::effect_color`]). An effect that draws its
/// default color stores the new color as its own. The light colors of the 3D effects stay as they
/// are.
fn map_effect_colors(a: &mut vectorcraft_doc::Appearance, f: &mut ColorMap<'_>) {
    let items = a.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut());
    for e in a.effects.iter_mut().chain(items) {
        if !(e.params.is_object() || e.params.is_null()) {
            continue;
        }
        let Some(color) = super::params::effect_color(&e.id, &e.params) else { continue };
        let n = f(&color, None, false);
        if n == color {
            continue;
        }
        match &mut e.params {
            Value::Object(m) => {
                m.insert("color".into(), json!(n));
            }
            p => *p = json!({ "color": n }),
        }
    }
}

/// `f` applied to the series paints, the label styles and the line rows that graph `g` keeps, which
/// its marks, labels and lines take each time it is drawn again. A default color kept with a size, a
/// weight or an opacity becomes the default of the color mode that `f` converts it to.
fn map_graph_colors(g: &mut vectorcraft_doc::GraphSpec, f: &mut ColorMap<'_>) {
    // A legend fill of the labels' own stays theirs when `f` makes it black. The default black legend fill stays the
    // default, so the labels on dark pie wedges are still drawn white.
    g.label_styles.mark_own_legend_fill();
    each_kept_paint(g, &mut |paint, defaults| match defaults.and_then(|d| Some((d, d.shown(paint)?))) {
        Some((d, shown)) => {
            if let Some(color) = d.like(&f(&shown, None, false)) {
                *paint = Paint::solid(color);
            }
        }
        None => map_paint_colors(paint, f),
    });
}

/// Apply `f` to solid colors, gradient stops, and freeform points, passing any swatch link and whether the stop has process plates.
fn map_paint_colors(p: &mut Paint, f: &mut ColorMap<'_>) {
    match p {
        Paint::Solid { color, swatch, tint } => *color = f(color, swatch.as_deref().map(|s| (s, *tint)), false),
        Paint::Gradient(g) => {
            for st in &mut g.gradient.stops {
                st.color = f(&st.color, st.swatch.as_deref().map(|s| (s, st.tint)), st.plates.is_some());
            }
            if let Some(freeform) = &mut g.freeform {
                for point in &mut freeform.points {
                    point.color = f(&point.color, None, false);
                }
            }
        }
        _ => {}
    }
}

fn values(c: &Color) -> Vec<f32> {
    match *c {
        Color::Rgb { r, g, b } => vec![r, g, b],
        Color::Cmyk { c, m, y, k } => vec![c, m, y, k],
        Color::Gray { k } => vec![k],
        Color::Lab { l, a, b } => vec![l, a, b],
    }
}

fn convert_color(_: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "color.convert";
    let col = p.get("color").and_then(color_value).ok_or_else(|| bad(C, "missing or invalid `color`"))?;
    let c = cms::active();
    let intent = intent_param(p, C)?.unwrap_or(c.settings().intent);
    let lab = c.lab(&col);
    let (model, vals) = match text_param(p, "to", C)?.unwrap_or("rgb") {
        "rgb" => ("rgb", json!(values(&c.convert(&col, Model::Rgb, intent)))),
        "cmyk" => ("cmyk", json!(values(&c.convert(&col, Model::Cmyk, intent)))),
        "gray" | "grayscale" => ("gray", json!(values(&c.convert(&col, Model::Gray, intent)))),
        "lab" => ("lab", json!([lab.l, lab.a, lab.b])),
        "oklch" => {
            // RGB numbers past 0..1 ([2, 2, 2]) display clipped, as `hex` reports them.
            let [l, ch, h] = vectorcraft_color::oklab::to_oklch(c.display_rgb(&col).map(|v| v.clamp(0.0, 1.0)));
            ("oklch", json!([l * 100.0, ch, h]))
        }
        other => return Err(bad(C, format!("unknown model `{other}`"))),
    };
    let de = c.gamut_error(&col);
    Ok(json!({
        "model": model,
        "values": vals,
        "hex": col.to_hex(),
        "lab": [lab.l, lab.a, lab.b],
        "outOfGamut": de > cms::GAMUT_THRESHOLD,
        "deltaE": de,
    }))
}

fn gamut_check(s: &mut Session, p: &Value) -> Result<Value> {
    let mut cols: Vec<Color> = vec![];
    let colors = p.get("colors").filter(|v| !v.is_null());
    if let Some(v) = colors.filter(|v| !v.is_array()) {
        return Err(bad("color.gamutCheck", format!("`colors` must be an array of colors, not {v}")));
    }
    if let Some(a) = colors.and_then(Value::as_array) {
        for v in a {
            cols.push(color_value(v).ok_or_else(|| bad("color.gamutCheck", format!("bad color {v}")))?);
        }
    } else {
        let st = s.doc()?;
        let ids = targets(s, p)?;
        let mut collect = |n: &vectorcraft_doc::Node| {
            let mut n = n.clone();
            proof::map_node_colors(&mut n, &mut |c, _| {
                cols.push(*c);
                *c
            });
        };
        if ids.is_empty() {
            for l in &st.doc.layers {
                collect(l);
            }
        } else {
            for id in ids {
                if let Some(n) = st.doc.node(id) {
                    collect(n);
                }
            }
        }
    }
    let c = cms::active();
    let mut out: BTreeMap<String, (f32, usize)> = BTreeMap::new();
    for col in &cols {
        let de = c.gamut_error(col);
        if de > cms::GAMUT_THRESHOLD {
            out.entry(col.to_hex()).or_insert((de, 0)).1 += 1;
        }
    }
    Ok(json!({
        "checked": cols.len(),
        "outOfGamut": out.iter().map(|(h, (de, n))| json!({"hex": h, "deltaE": de, "count": n})).collect::<Vec<_>>(),
    }))
}

/// The proof state in replies. While every plate shows, `separations` lists the active document's
/// plates, those of the placed files read already included.
fn view_json(s: &Session, v: &proof::ProofView) -> Value {
    let separations = if v.every_plate && s.active().is_some() {
        Some(separation_plates(s, proof::PlacedFiles::Held).0.into_iter().map(|plate| plate.name).collect())
    } else {
        v.separations.clone()
    };
    json!({
        "target": v.setup.target.id(),
        "intent": v.setup.intent.id(),
        "simulatePaper": v.setup.simulate_paper,
        "preserveNumbers": v.setup.preserve_numbers,
        "simulateBlack": v.setup.simulate_black,
        "proofColors": v.proof_colors,
        "overprintPreview": v.overprint,
        "separations": separations,
        "allPlates": v.every_plate,
    })
}

fn proof_setup(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "view.proofSetup";
    let mut v = proof::view();
    setup_params(p, &mut v.setup, C)?;
    if let Some(on) = on_param(p, "proof", C)? {
        v.proof_colors = on;
    }
    if text_param(p, "target", C)?.is_some() {
        use_device(&v.setup.target).map_err(|e| bad(C, e))?;
    }
    store_view(s, v.clone());
    Ok(view_json(s, &v))
}

/// Take the proof setup settings `p` gives (`target`, `intent`, `simulatePaper`, `preserveNumbers`
/// and `simulateBlack`, as `view.proofSetup` reads them) into `setup`. A `cmyk:` or `rgb:` target
/// must name a CMYK or RGB profile that is listed, not one only an open document carries. The caller
/// reads the profile's file once every setting is known to be valid ([`check_device_file`], [`use_device`]).
fn setup_params(p: &Value, setup: &mut cms::ProofSetup, cmd: &str) -> Result<()> {
    if let Some(t) = text_param(p, "target", cmd)? {
        let t = ProofTarget::parse(t).ok_or_else(|| bad(cmd, format!("unknown proof target `{t}`")))?;
        if let ProofTarget::Cmyk(name) = &t
            && !cms::profile(name).is_some_and(|k| k.kind == cms::ProfileKind::Cmyk)
        {
            return Err(bad(cmd, format!("unknown CMYK profile `{name}`")));
        }
        if let ProofTarget::Rgb(name) = &t
            && !cms::profile(name).is_some_and(|k| k.kind == cms::ProfileKind::Rgb)
        {
            return Err(bad(cmd, format!("unknown RGB profile `{name}`")));
        }
        if let Some(name) = carried_target(&t) {
            return Err(bad(cmd, format!("`{name}` is carried by an open document: load its file with color.loadProfile to proof with it")));
        }
        setup.target = t;
    }
    if let Some(i) = intent_param(p, cmd)? {
        setup.intent = i;
    }
    setup.simulate_paper = switch_or(p, "simulatePaper", setup.simulate_paper, cmd)?;
    setup.preserve_numbers = switch_or(p, "preserveNumbers", setup.preserve_numbers, cmd)?;
    setup.simulate_black = switch_or(p, "simulateBlack", setup.simulate_black, cmd)?;
    Ok(())
}

/// The profile proof target `t` names when only an open document carries it: the proof view and a
/// proof setup file keep its name, and outlive the document.
fn carried_target(t: &ProofTarget) -> Option<&str> {
    match t {
        ProofTarget::Cmyk(name) | ProofTarget::Rgb(name) => Some(name.as_str()).filter(|name| cms::profile_is_document_scoped(name)),
        _ => None,
    }
}

/// The profile proof target `t` names, with the color model it has to have.
fn device_profile(t: &ProofTarget) -> Option<(&str, cms::ProfileKind)> {
    match t {
        ProofTarget::Cmyk(name) => Some((name.as_str(), cms::ProfileKind::Cmyk)),
        ProofTarget::Rgb(name) => Some((name.as_str(), cms::ProfileKind::Rgb)),
        _ => None,
    }
}

/// `Ok` when the profile `t` names can be read and used now. The profile is not kept in use, so a
/// setup that is only written to a file leaves an installed profile as it was.
fn check_device_file(t: &ProofTarget) -> std::result::Result<(), String> {
    device_profile(t).map_or(Ok(()), |(name, kind)| cms::check_profile(name, kind)).map_err(|e| e.to_string())
}

/// [`check_device_file`] for the proof view, which keeps the profile in use as it was read.
fn use_device(t: &ProofTarget) -> std::result::Result<(), String> {
    device_profile(t).map_or(Ok(()), |(name, kind)| cms::validate_profile(name, kind)).map_err(|e| e.to_string())
}

/// Make `v` the proof view and redraw every document. When `v` equals the current view, the view
/// and the revisions stay as they are; Separations Preview's visible plates are compared as a set, and
/// not at all while both views show every plate.
fn store_view(s: &mut Session, v: proof::ProofView) {
    let shown = |v: &proof::ProofView| proof::ProofView {
        separations: v.separations.as_ref().map(|vis| {
            if v.every_plate {
                return Vec::new();
            }
            let mut vis = vis.clone();
            vis.sort();
            vis.dedup();
            vis
        }),
        ..v.clone()
    };
    if shown(&v) != shown(&proof::view()) {
        proof::set_view(v);
        touch_all(s);
    }
}

/// Turn Overprint Preview on, as `view.overprintPreview` with `on` true does.
pub(crate) fn turn_on_overprint_preview(s: &mut Session) {
    let mut v = proof::view();
    v.overprint = true;
    store_view(s, v);
}

fn toggle_view(s: &mut Session, p: &Value, cmd: &str, f: impl FnOnce(&mut proof::ProofView, Option<bool>)) -> Result<Value> {
    let on = on_param(p, "on", cmd)?;
    let mut v = proof::view();
    f(&mut v, on);
    store_view(s, v.clone());
    Ok(view_json(s, &v))
}

fn placed_plates_complete(found: &proof::PlacedPlates) -> bool {
    found.complete && found.has_full_bytes()
}

/// The active document's plates, whether the scan completed with full bytes still available, and whether the scan itself completed.
fn separation_plates(s: &Session, files: proof::PlacedFiles) -> (Vec<proof::Plate>, bool, bool) {
    s.active().map_or_else(
        || (Vec::new(), true, true),
        |d| {
            let found = proof::placed_plates(&d.doc, files);
            let complete = placed_plates_complete(&found);
            (found.plates, complete, found.complete)
        },
    )
}

fn plates_json(plates: &[proof::Plate], incomplete: bool) -> Value {
    let v = proof::view();
    let mut reply = json!({
        "on": v.separations.is_some(),
        "allPlates": v.every_plate,
        "colorSinglePlate": v.color_single_plate,
        "plates": plates.iter().map(|pl| json!({
            "name": pl.name,
            "spot": pl.spot,
            "visible": v.shows_plate(&pl.name),
            "rgb": pl.rgb,
        })).collect::<Vec<_>>(),
    });
    if incomplete {
        reply["incomplete"] = json!(true);
    }
    reply
}

fn sample_plate(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "color.samplePlate";
    let x = super::f64_req(p, "x", C)?;
    let y = super::f64_req(p, "y", C)?;
    let plate = text_param(p, "plate", C)?.ok_or_else(|| bad(C, "missing plate name"))?;
    let state = s.doc()?;
    let doc = &state.doc;
    let found = proof::placed_plates(doc, proof::PlacedFiles::Every);
    if !found.plates.iter().any(|entry| entry.name == plate) {
        let reason = if found.complete { "unknown plate" } else { "unknown plate (a placed file could not be read)" };
        return Err(bad(C, reason));
    }
    let mut renderer = vectorcraft_render::Renderer::new();
    // The plate maps the effect inputs, so its draw cannot settle the preview's deferred stages.
    let failed = vectorcraft_render::decode_failures();
    let percent = vectorcraft_plugins::deferred::Deferrals::new()
        .view(|| proof::sample_plate(&mut renderer, doc, &proof::view().setup, plate, craft_geom::Point::new(x, y)));
    super::rasterfx::refuse_without_inks(failed)?;
    let percent = percent.ok_or_else(|| bad(C, "point cannot be sampled"))?;
    let mut reply = json!({ "plate": plate, "percent": percent });
    if !placed_plates_complete(&found) {
        reply["incomplete"] = json!(true);
    }
    Ok(reply)
}

fn separations(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "view.separationsPreview";
    let mut v = proof::view();
    if let Some(in_color) = on_param(p, "colorSinglePlate", C)? {
        v.color_single_plate = in_color;
    }
    let on = on_param(p, "on", C)?;
    let every = match p.get("allPlates") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(true)) => true,
        Some(_) => return Err(bad(C, "`allPlates` must be true; `toggle`, `only` or `plates` hides plates")),
    };
    let read_files = on_param(p, "readFiles", C)?.unwrap_or(true);
    // Showing plates needs the inks of every placed file, unless the caller takes those of the files
    // read already; leaving the preview, or an option of it changed while it is off, reads no file.
    let named = every || ["plates", "only", "soloToggle", "toggle"].iter().any(|key| p.get(*key).is_some_and(|v| !v.is_null()));
    let shows = named || on.unwrap_or(v.separations.is_some());
    let files = match (shows, read_files) {
        (true, true) => proof::PlacedFiles::Every,
        (true, false) => proof::PlacedFiles::Held,
        (false, _) => proof::PlacedFiles::Read,
    };
    let (plates, complete, scan_complete) = separation_plates(s, files);
    let all: Vec<String> = match s.active() {
        Some(_) => plates.iter().map(|p| p.name.clone()).collect(),
        None => cms::PROCESS_PLATES.iter().map(|s| s.to_string()).collect(),
    };
    let check = |n: &str| -> Result<String> {
        if all.iter().any(|a| a == n) {
            return Ok(n.to_string());
        }
        let note = match (scan_complete, read_files) {
            (true, _) => "",
            (false, true) => " (a placed file could not be read)",
            (false, false) => " (a placed file has not been read, and `readFiles` is false)",
        };
        Err(bad(C, format!("unknown plate `{n}`{note}")))
    };
    if v.every_plate {
        v.show_every_plate(&all);
    }
    match on {
        Some(true) if v.separations.is_none() => v.show_every_plate(&all),
        Some(false) => (v.separations, v.every_plate) = (None, false),
        _ => {}
    }
    if every {
        v.show_every_plate(&all);
    }
    if let Some(names) = p.get("plates").filter(|names| !names.is_null()) {
        v.show_plates(listed_plates(names, &all, &check, C)?);
    }
    if let Some(n) = text_param(p, "only", C)? {
        v.show_plates(vec![check(n)?]);
    }
    // The panel's Alt-click on a plate's eye: that plate alone, or every plate when it already
    // shows alone among the active document's plates.
    if let Some(n) = text_param(p, "soloToggle", C)? {
        let n = check(n)?;
        let alone = v.separations.as_ref().is_some_and(|vis| all.iter().filter(|a| vis.contains(a)).eq([&n]));
        if alone { v.show_every_plate(&all) } else { v.show_plates(vec![n]) }
    }
    if let Some(n) = text_param(p, "toggle", C)? {
        toggle_plate(&mut v, check(n)?, &all);
    }
    store_view(s, v);
    Ok(plates_json(&plates, shows && !complete))
}

/// The plates that the `plates` param `names` lists, each once and passed by `check`; `all` are the
/// active document's plates.
fn listed_plates(names: &Value, all: &[String], check: &dyn Fn(&str) -> Result<String>, cmd: &str) -> Result<Vec<String>> {
    let Some(names) = names.as_array().filter(|names| names.iter().all(Value::is_string)) else {
        let key = "plates";
        return Err(bad(cmd, format!("`{key}` must be an array of these names: {}", all.join(", "))));
    };
    let mut listed: Vec<String> = Vec::new();
    for name in names.iter().filter_map(Value::as_str) {
        let name = check(name)?;
        if !listed.contains(&name) {
            listed.push(name);
        }
    }
    Ok(listed)
}

/// Hide the plate `name`, or show it when it is hidden; `all` are the active document's plates.
/// Hiding one leaves a list of the others, so a plate found later is hidden. Showing the last hidden
/// one shows every plate, those found later included.
fn toggle_plate(v: &mut proof::ProofView, name: String, all: &[String]) {
    let mut shown = v.separations.take().unwrap_or_else(|| all.to_vec());
    if let Some(i) = shown.iter().position(|x| *x == name) {
        shown.remove(i);
        v.show_plates(shown);
        return;
    }
    shown.push(name);
    let every = {
        let shown: HashSet<&str> = shown.iter().map(String::as_str).collect();
        all.iter().all(|name| shown.contains(name.as_str()))
    };
    if every {
        v.show_every_plate(all);
    } else {
        v.show_plates(shown);
    }
}

fn set_spot(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.setSpot";
    let name = text_param(p, "name", C)?.ok_or_else(|| bad(C, "missing `name`"))?.to_string();
    let spot = switch_or(p, "spot", true, C)?;
    let sw = s.doc()?.doc.swatch(&name).ok_or_else(|| bad(C, format!("no swatch `{name}`")))?;
    if !matches!(sw.paint, Paint::Solid { .. }) {
        return Err(bad(C, "only solid-colour swatches can be spot colours"));
    }
    if sw.spot != spot {
        let n = name.clone();
        let colorized_ok = super::paint::check_colorized(&s.doc()?.doc).is_ok();
        s.edit("Swatch Options", |d, _| {
            if let Some(w) = d.swatch_mut(&n) {
                w.spot = spot;
                if spot {
                    w.global = true;
                }
            }
            super::paint::check_colorized_kept(colorized_ok, d).map_err(|e| bad(C, e))
        })?;
    }
    Ok(json!({"name": name, "spot": spot}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The policies come from the settings snapshot the question was built from, not from the
    /// working settings as they are when the policies run.
    #[test]
    fn open_policies_use_the_snapshot_they_are_given() {
        let tagged = |d: &mut vectorcraft_doc::Document| d.color_profiles.rgb = Some(cms::canonical_name(cms::WIDE_GAMUT_RGB).to_string());
        let snapshot = ColorSettings { rgb_policy: Policy::Off, ..ColorSettings::default() };
        let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
        tagged(&mut d);
        let (notes, changed) = apply_open_policies_choosing(&mut d, None, None, &snapshot).unwrap();
        assert!(changed, "the Off policy of the snapshot takes the profile off");
        assert_eq!(d.color_profiles.rgb, None);
        assert!(notes.iter().any(|n| n.contains("policy is")), "{notes:?}");
    }

    /// The name of a profile comes from a file: a question shows it on one line, without characters
    /// that can't be seen or that turn text around, and cut at the limit.
    #[test]
    fn a_question_shows_a_profile_name_on_one_short_line() {
        let shown = |name: &str| ProfileQuestion::about(ColorMode::Rgb, Some(name), &ColorSettings::default()).profile.unwrap();
        assert_eq!(shown("Display P3"), "Display P3");
        assert_eq!(shown(" My\r\n\tprofile\u{0} \u{202E}2\u{2069} "), "My profile 2");
        assert_eq!(shown("\u{7}\u{200F}\u{2028}"), "Untitled profile", "a name with nothing to show");
        assert_eq!(shown(""), "Untitled profile");
        let long = "é".repeat(MAX_SHOWN_PROFILE_NAME);
        assert_eq!(shown(&long), long, "a name of the limit is whole");
        let cut = shown(&format!("{long}é"));
        assert_eq!(cut, format!("{}…", "é".repeat(MAX_SHOWN_PROFILE_NAME - 1)), "a longer name is cut");
        assert_eq!(cut.chars().count(), MAX_SHOWN_PROFILE_NAME, "the ellipsis counts");
        assert_eq!(shown(&format!("{long}  \n")), long, "nothing is cut but spaces");
    }
}
