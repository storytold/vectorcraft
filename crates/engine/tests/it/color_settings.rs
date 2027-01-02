//! Edit → Color Settings and Assign Profile with non-default profiles. The Color Settings are
//! process-wide and every colour shown or rendered goes through them, so each test runs in a
//! process of its own instead of next to others, which would see the switched working spaces mid-test.

use std::sync::{Mutex, MutexGuard};

use craft_geom::Affine;
use serde_json::json;
use vectorcraft_color::{Color, cms};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::colormgmt::{PROFILES_KEY, ProfileChoice, ProfileIssue, doc_profiles};
use vectorcraft_engine::cmd::fileio::{KEPT_LINKS, OLD_INK_COLORS};
use vectorcraft_engine::store::MAX_PRESET_FILE;
use vectorcraft_render::{RenderOptions, Renderer};
use vectorcraft_testkit::fixtures::{exec, id_of, rect, select, session};
use vectorcraft_testkit::in_own_process;

/// Part of the warning about an embedded CMYK profile that can't be used.
// test-lint: allow copied-message an integration test sees only the public API, and the crate keeps this text private
const UNUSABLE_CMYK_PROFILE: &str = "the CMYK profile the image embeds can't be used";

/// The active Color Settings: one test at a time.
fn settings() -> MutexGuard<'static, ()> {
    static SETTINGS: Mutex<()> = Mutex::new(());
    SETTINGS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The working Color Settings as a test found them, put back when it ends (a failing one too)
/// before the next test takes its turn.
struct Restored(cms::ColorSettings, #[allow(dead_code)] MutexGuard<'static, ()>);

impl Drop for Restored {
    fn drop(&mut self) {
        let _ = cms::set_active(&self.0);
    }
}

/// [`settings`], with the working Color Settings put back afterwards.
fn restored_settings() -> Restored {
    let g = settings();
    Restored(cms::working_settings(), g)
}

#[test]
fn color_settings_lists_profiles_and_validates() {
    if !in_own_process("color_settings::color_settings_lists_profiles_and_validates") {
        return;
    }
    let _g = settings();
    let mut s = session();
    let r = s.execute("edit.colorSettings", &json!({})).unwrap();
    let names: Vec<&str> = r["profiles"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert!(names.contains(&cms::GENERIC_CMYK) && names.contains(&cms::SRGB) && names.contains(&cms::DEVICE_CMYK));
    assert!(s.execute("edit.colorSettings", &json!({"cmyk": "Missing.icc"})).is_err());
    assert_eq!(cms::active_settings().cmyk, r["cmyk"].as_str().unwrap(), "failed change leaves settings alone");
    let before = r["bpc"].as_bool().unwrap();
    let r2 = s.execute("edit.colorSettings", &json!({"bpc": !before})).unwrap();
    assert_eq!(r2["bpc"], !before);
    s.execute("edit.colorSettings", &json!({"bpc": before})).unwrap();
    assert!(s.execute("color.loadProfile", &json!({"path": "/nonexistent/x.icc"})).is_err());
}

#[test]
fn legacy_profile_name_resolves_in_commands_and_files() {
    if !in_own_process("color_settings::legacy_profile_name_resolves_in_commands_and_files") {
        return;
    }
    let _g = settings();
    let (old, _) = cms::LEGACY_NAMES[0];
    let mut s = session();
    let before = cms::active_settings();
    let r = s.execute("edit.colorSettings", &json!({"rgb": old})).unwrap();
    assert_eq!(r["rgb"], cms::WIDE_GAMUT_RGB);
    assert_eq!(cms::active_settings().rgb, cms::WIDE_GAMUT_RGB);
    let names: Vec<&str> = r["profiles"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert!(names.contains(&cms::WIDE_GAMUT_RGB) && !names.contains(&old));
    let r = s.execute("edit.assignProfile", &json!({"rgb": old})).unwrap();
    assert_eq!(r["rgb"], cms::WIDE_GAMUT_RGB, "stored under the current name");
    // A document saved by an older version names the profile the old way.
    let mut d = (*s.doc().unwrap().doc).clone();
    d.unknown.insert(PROFILES_KEY.into(), json!({"rgb": old, "cmyk": null}));
    let back = vectorcraft_format::load(&vectorcraft_format::save(&d, false)).unwrap();
    assert_eq!(doc_profiles(&back), (Some(cms::WIDE_GAMUT_RGB.to_string()), None));
    cms::set_active(&before).unwrap();
}

/// Assigning a profile other than the working space replaces the active color settings and raises
/// the other open documents' revisions.
#[test]
fn assigning_another_profile_replaces_the_active_color_settings() {
    if !in_own_process("color_settings::assigning_another_profile_replaces_the_active_color_settings") {
        return;
    }
    let _g = settings();
    let mut s = session();
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let before = cms::active_settings();
    assert_ne!(before.cmyk, cms::DEVICE_CMYK);
    let active = cms::active();
    let other = s.documents()[0].revision;
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK}));
    assert_eq!(cms::active_settings().cmyk, cms::DEVICE_CMYK);
    assert!(!std::sync::Arc::ptr_eq(&active, &cms::active()), "the active color settings were not replaced");
    assert!(s.documents()[0].revision > other, "the other document's revision did not change");
    cms::set_active(&before).unwrap();
}

/// Assign Profile tags the document and leaves the working spaces: Color Settings shows the
/// working spaces, a later change to it saves them and not the assigned profile, and taking the
/// profile off the document brings the working spaces back.
#[test]
fn assign_profile_leaves_the_working_spaces() {
    if !in_own_process("color_settings::assign_profile_leaves_the_working_spaces") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("assign-profile");
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    let file = dir.join("Color Settings.json");
    let mut s = session();
    s.attach_color_settings(file.clone());
    let working = cms::working_settings();
    assert_ne!(working.cmyk, cms::DEVICE_CMYK);
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK}));
    assert_eq!(cms::active_settings().cmyk, cms::DEVICE_CMYK, "the document draws through its profile");
    assert_eq!(cms::working_settings(), working);
    assert!(!file.exists(), "Assign Profile saves no Color Settings");
    let r = exec(&mut s, "edit.colorSettings", json!({}));
    assert_eq!(r["cmyk"], working.cmyk.as_str(), "Color Settings shows the working CMYK space");
    exec(&mut s, "edit.colorSettings", json!({"intent": "perceptual"}));
    let saved: cms::ColorSettings = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!((saved.cmyk.as_str(), saved.intent), (working.cmyk.as_str(), cms::Intent::Perceptual));
    assert_eq!(cms::active_settings().cmyk, cms::DEVICE_CMYK, "the document still draws through its profile");
    exec(&mut s, "edit.assignProfile", json!({"cmyk": null}));
    assert_eq!(cms::active_settings(), cms::working_settings(), "no profile: the working spaces");
}

/// A loaded profile that is assigned but is not a working space can be removed: the working space
/// takes its place in the active settings, and the working spaces stay as they are.
#[test]
fn removing_an_assigned_profile_puts_the_working_space_back() {
    if !in_own_process("color_settings::removing_an_assigned_profile_puts_the_working_space_back") {
        return;
    }
    const NAME: &str = "Assigned CMYK";
    let _g = settings();
    let _reset = ColorSettingsReset { profile: Some(NAME), paths: vec![] };
    cms::register_icc(&cms::icc_bytes(cms::GENERIC_CMYK).unwrap(), Some(NAME.into())).unwrap();
    let mut s = session();
    let working = cms::working_settings();
    exec(&mut s, "edit.assignProfile", json!({"cmyk": NAME}));
    assert_eq!(cms::active_settings().cmyk, NAME);
    let revision = s.doc().unwrap().revision;
    let r = exec(&mut s, "color.removeProfile", json!({"name": NAME}));
    assert_eq!(r["removed"], NAME);
    assert_eq!(cms::active_settings(), working, "the working CMYK space is in use again");
    assert_eq!(cms::working_settings(), working);
    assert!(s.doc().unwrap().revision > revision, "the canvas redraws");
}

/// Loading the file of an assigned profile in use again keeps it in use, loading it after it was
/// removed puts it back in use, and the working spaces stay as they are.
#[test]
fn loading_an_assigned_profile_again_keeps_it_in_use() {
    if !in_own_process("color_settings::loading_an_assigned_profile_again_keeps_it_in_use") {
        return;
    }
    const NAME: &str = "Assigned P";
    let _g = settings();
    let dir = fresh_dir("reload-assigned");
    let _reset = ColorSettingsReset { profile: Some(NAME), paths: vec![dir.clone()] };
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("assigned.icc");
    std::fs::write(&path, icc_named(NAME)).unwrap();
    let mut s = session();
    let working = cms::working_settings();
    let load = |s: &mut Session| assert_eq!(exec(s, "color.loadProfile", json!({"path": path.to_str().unwrap()}))["name"], NAME);
    load(&mut s);
    exec(&mut s, "edit.assignProfile", json!({"rgb": NAME}));
    let before = cms::active();
    load(&mut s);
    assert_eq!(cms::active_settings().rgb, NAME, "the assigned profile stays in use");
    assert!(!std::sync::Arc::ptr_eq(&before, &cms::active()), "the new file is in use");
    exec(&mut s, "color.removeProfile", json!({"name": NAME}));
    assert_eq!(cms::active_settings(), working);
    load(&mut s);
    assert_eq!(cms::active_settings().rgb, NAME, "loaded again, the assigned profile is in use");
    assert_eq!(cms::working_settings(), working);
}

/// A document behind the front one draws through its own assigned profile: loading that profile's
/// file again or removing it redraws the document, and the front document stays as it was.
#[test]
fn loading_or_removing_a_back_documents_profile_redraws_it() {
    if !in_own_process("color_settings::loading_or_removing_a_back_documents_profile_redraws_it") {
        return;
    }
    const NAME: &str = "Back RGB P";
    let _g = settings();
    let dir = fresh_dir("back-assigned");
    let _reset = ColorSettingsReset { profile: Some(NAME), paths: vec![dir.clone()] };
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("back.icc");
    std::fs::write(&path, icc_named(NAME)).unwrap();
    let mut s = session();
    let load = |s: &mut Session| assert_eq!(exec(s, "color.loadProfile", json!({"path": path.to_str().unwrap()}))["name"], NAME);
    load(&mut s);
    exec(&mut s, "edit.assignProfile", json!({"rgb": NAME}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let revisions = |s: &Session| s.documents().iter().map(|d| d.revision).collect::<Vec<_>>();
    let before = revisions(&s);
    load(&mut s);
    let loaded = revisions(&s);
    assert!(loaded[0] > before[0], "the back document assigned the profile redraws after a load");
    assert_eq!(loaded[1], before[1], "the front document does not use it");
    exec(&mut s, "color.removeProfile", json!({"name": NAME}));
    let removed = revisions(&s);
    assert!(removed[0] > loaded[0], "the back document assigned the profile redraws after a removal");
    assert_eq!(removed[1], loaded[1], "the front document does not use it");
}

/// A batch that assigns a profile and then changes the color mode, as Document Setup's OK does,
/// converts the colors through the profile it assigns.
#[test]
fn a_batch_converts_through_the_profile_it_assigns() {
    if !in_own_process("color_settings::a_batch_converts_through_the_profile_it_assigns") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let blue = |s: &mut Session| {
        let id = rect(s, 10.0, 10.0, 50.0, 50.0);
        exec(s, "paint.setFill", json!({"ids": [id.0], "color": "#3366cc"}));
        id
    };
    let fill = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint().color();
    let mut working = session();
    let w = blue(&mut working);
    exec(&mut working, "file.documentColorMode", json!({"mode": "cmyk"}));
    let mut tagged = session();
    let a = blue(&mut tagged);
    let steps = json!([
        {"command": "edit.assignProfile", "params": {"cmyk": cms::DEVICE_CMYK}},
        {"command": "file.documentColorMode", "params": {"mode": "cmyk"}},
    ]);
    exec(&mut tagged, "command.batch", json!({"commands": steps}));
    let converted = fill(&tagged, a);
    assert_ne!(converted, fill(&working, w), "converted through the working CMYK space");
    let mut device = session();
    let b = blue(&mut device);
    exec(&mut device, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
    exec(&mut device, "file.documentColorMode", json!({"mode": "cmyk"}));
    assert_eq!(converted, fill(&device, b));
}

/// The profiles a document is assigned are in use while it is in front: a new or opened document
/// assigned none draws through the working spaces, switching back to the assigned document puts its
/// profile in use again, and closing a document puts the profiles of the document left in front, or
/// with none open the working spaces, in use.
#[test]
fn assigned_profiles_follow_the_front_document() {
    if !in_own_process("color_settings::assigned_profiles_follow_the_front_document") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("front-profiles");
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    std::fs::create_dir_all(&dir).unwrap();
    let tagged = dir.join("tagged.vectorcraft");
    let mut s = session();
    let working = cms::working_settings();
    assert_ne!(working.cmyk, cms::DEVICE_CMYK);
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK}));
    exec(&mut s, "file.saveAs", json!({"path": tagged.to_str().unwrap()}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    assert_eq!(cms::active_settings(), working, "a new document draws through the working spaces");
    exec(&mut s, "document.activate", json!({"index": 0}));
    assert_eq!(cms::active_settings().cmyk, cms::DEVICE_CMYK, "back in front, the document draws through its profile");
    assert!(s.set_active(1));
    assert_eq!(cms::active_settings(), working, "a tab switch to the untagged document");
    exec(&mut s, "file.close", json!({}));
    assert_eq!(cms::active_settings().cmyk, cms::DEVICE_CMYK, "the document left in front draws through its profile");
    exec(&mut s, "file.close", json!({}));
    assert_eq!(cms::active_settings(), working, "no document open: the working spaces");
    exec(&mut s, "document.open", json!({"path": tagged.to_str().unwrap()}));
    assert_eq!(cms::active_settings().cmyk, cms::DEVICE_CMYK, "an opened document draws through its saved profile");
}

/// Undo and Redo of Assign Profile, and File › Revert to a file assigned no profile, put the
/// profiles the document has then in use.
#[test]
fn undo_redo_and_revert_put_the_document_profiles_in_use() {
    if !in_own_process("color_settings::undo_redo_and_revert_put_the_document_profiles_in_use") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("undo-profiles");
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    std::fs::create_dir_all(&dir).unwrap();
    let untagged = dir.join("untagged.vectorcraft");
    let mut s = session();
    let working = cms::working_settings();
    exec(&mut s, "file.saveAs", json!({"path": untagged.to_str().unwrap()}));
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK}));
    assert_eq!(cms::active_settings().cmyk, cms::DEVICE_CMYK);
    exec(&mut s, "edit.undo", json!({}));
    assert_eq!(doc_profiles(&s.doc().unwrap().doc), (None, None));
    assert_eq!(cms::active_settings(), working, "undone: the working spaces");
    exec(&mut s, "edit.redo", json!({}));
    assert_eq!(doc_profiles(&s.doc().unwrap().doc), (None, Some(cms::DEVICE_CMYK.to_string())));
    assert_eq!(cms::active_settings().cmyk, cms::DEVICE_CMYK, "redone: the assigned profile");
    exec(&mut s, "file.revert", json!({}));
    assert_eq!(doc_profiles(&s.doc().unwrap().doc), (None, None));
    assert_eq!(cms::active_settings(), working, "reverted: the working spaces");
}

/// A batch that assigns a profile and then fails puts the document back without it, and the
/// working spaces back in use.
#[test]
fn a_failed_batch_puts_the_profiles_in_use_back() {
    if !in_own_process("color_settings::a_failed_batch_puts_the_profiles_in_use_back") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    let working = cms::working_settings();
    let steps = json!([
        {"command": "edit.assignProfile", "params": {"cmyk": cms::DEVICE_CMYK}},
        {"command": "document.activate", "params": {"index": 99}},
    ]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert_eq!(doc_profiles(&s.doc().unwrap().doc), (None, None));
    assert_eq!(cms::active_settings(), working);
}

/// A batch step that switches documents makes the next step convert through the profiles of the
/// document it switched to, not those of the document the batch began in.
#[test]
fn a_batch_converts_the_document_it_switches_to_through_its_profiles() {
    if !in_own_process("color_settings::a_batch_converts_the_document_it_switches_to_through_its_profiles") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let blue = |s: &mut Session| {
        let id = rect(s, 10.0, 10.0, 50.0, 50.0);
        exec(s, "paint.setFill", json!({"ids": [id.0], "color": "#3366cc"}));
        id
    };
    let fill = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint().color();
    let mut working = session();
    let w = blue(&mut working);
    exec(&mut working, "file.documentColorMode", json!({"mode": "cmyk"}));
    let mut s = session();
    let b = blue(&mut s);
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK}));
    let steps = json!([
        {"command": "document.activate", "params": {"index": 0}},
        {"command": "file.documentColorMode", "params": {"mode": "cmyk"}},
    ]);
    exec(&mut s, "command.batch", json!({"commands": steps}));
    assert_eq!(s.active_index(), Some(0));
    assert_eq!(fill(&s, b), fill(&working, w), "converted through the working CMYK space");
}

/// View › Proof Setup › Working CMYK simulates the working CMYK space of Color Settings in a
/// document assigned another CMYK profile, in Proof Colors and in Separations Preview, and a change
/// of the working CMYK space shows in the next proof while the document keeps its profile.
#[test]
fn working_cmyk_proofs_a_tagged_document_through_the_working_space() {
    if !in_own_process("color_settings::working_cmyk_proofs_a_tagged_document_through_the_working_space") {
        return;
    }
    const NAME: &str = "Tagged CMYK";
    let _g = settings();
    let _reset = ColorSettingsReset { profile: Some(NAME), paths: vec![] };
    cms::register_icc(&cms::icc_bytes(cms::GENERIC_CMYK).unwrap(), Some(NAME.into())).unwrap();
    let proof = cms::ProofSetup::default();
    assert_eq!(proof.target, cms::ProofTarget::WorkingCmyk);
    let (blue, inks) = ([0.2, 0.4, 0.8], [0.6, 0.3, 0.0, 0.1]);
    let mut s = session();
    exec(&mut s, "edit.assignProfile", json!({"cmyk": NAME}));
    let (active, working) = (cms::active(), cms::working());
    assert_eq!(active.settings().cmyk, NAME);
    assert_eq!(active.proof_srgb(blue, &proof), working.proof_srgb(blue, &proof), "Proof Colors");
    assert_eq!(active.proof_cmyk_to_srgb(inks, &proof), working.proof_cmyk_to_srgb(inks, &proof), "Separations Preview");
    let _ = active.proof_lut(&proof);
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
    let (active, working) = (cms::active(), cms::working());
    assert_eq!(active.settings().cmyk, NAME, "the document keeps its profile");
    let lut = active.proof_lut(&proof);
    let fresh = cms::ProofLut::build(|rgb| working.proof_srgb(rgb, &proof));
    for px in [[51, 102, 204], [230, 30, 30], [20, 160, 40], [128, 128, 128]] {
        assert_eq!(lut.apply8(px), fresh.apply8(px), "the proof of {px:?} through the new working CMYK space");
    }
}

/// Separations Preview follows the Color Settings and the profiles loaded: a renderer draws a gray
/// square on the Black plate through the new working CMYK profile, and the four process plates
/// through a proof profile loaded again under the same name, as a new renderer draws them.
#[test]
fn separations_preview_draws_through_new_color_settings() {
    if !in_own_process("color_settings::separations_preview_draws_through_new_color_settings") {
        return;
    }
    let _g = settings();
    let mut s = session();
    let gray = rect(&mut s, 20.0, 20.0, 160.0, 120.0);
    exec(&mut s, "paint.setFill", json!({"ids": [gray.0], "color": "#808080"}));
    // The proof and Overprint Preview options the canvas takes from the view state the
    // commands set.
    let canvas = || RenderOptions {
        proof: vectorcraft_render::proof::active_proof(),
        overprint_preview: vectorcraft_render::proof::overprint_preview_on(),
        background: Some([255, 255, 255, 255]),
        ..Default::default()
    };
    let frame = |r: &mut Renderer, s: &Session| r.render(&s.doc().unwrap().doc, 400, 300, Affine::IDENTITY, &canvas()).pixels;
    exec(&mut s, "view.separationsPreview", json!({"only": "Black"}));
    let mut r = Renderer::new();
    let before = frame(&mut r, &s);
    let old = cms::active_settings();
    s.execute("edit.colorSettings", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    let fresh = frame(&mut Renderer::new(), &s);
    let warm = frame(&mut r, &s);
    cms::set_active(&old).unwrap();
    assert!(fresh != before, "the new profile changes the plate");
    assert!(warm == fresh);
    let name = "Separations Proof CMYK";
    cms::register_icc(&cms::icc_bytes(cms::GENERIC_CMYK).unwrap(), Some(name.into())).unwrap();
    exec(&mut s, "view.proofSetup", json!({"target": format!("cmyk:{name}")}));
    exec(&mut s, "view.separationsPreview", json!({"plates": ["Cyan", "Magenta", "Yellow", "Black"]}));
    let before = frame(&mut r, &s);
    cms::register_icc(&cms::icc_bytes(cms::DEVICE_CMYK).unwrap(), Some(name.into())).unwrap();
    let fresh = frame(&mut Renderer::new(), &s);
    let warm = frame(&mut r, &s);
    exec(&mut s, "view.proofSetup", json!({"target": "workingCmyk"}));
    exec(&mut s, "view.separationsPreview", json!({"on": false}));
    assert!(fresh != before, "the profile loaded again changes the plates");
    assert!(warm == fresh);
}

/// Raster effects follow the Color Settings: a blurred CMYK fill, and a white square's drop shadow
/// in a CMYK color, are drawn again through the new working CMYK profile, in a frame drawn while
/// interacting (as during a dialog's preview) and after it.
#[test]
fn raster_effects_draw_through_new_color_settings() {
    if !in_own_process("color_settings::raster_effects_draw_through_new_color_settings") {
        return;
    }
    let _g = settings();
    let mut s = session();
    let blurred = rect(&mut s, 20.0, 20.0, 160.0, 120.0);
    exec(&mut s, "paint.setFill", json!({"ids": [blurred.0], "color": {"c": 0, "m": 60, "y": 100, "k": 0}}));
    exec(&mut s, "effect.apply", json!({"ids": [blurred.0], "effect": "blur.gaussian", "params": {"radius": 2}}));
    let lit = rect(&mut s, 220.0, 20.0, 120.0, 120.0);
    exec(&mut s, "paint.setFill", json!({"ids": [lit.0], "color": "#ffffff"}));
    let cyan = json!({"model": "cmyk", "c": 1.0, "m": 0.0, "y": 0.0, "k": 0.0});
    let shadow = json!({"x": 8, "y": 8, "blur": 1, "opacity": 100, "mode": "normal", "color": cyan});
    exec(&mut s, "effect.apply", json!({"ids": [lit.0], "effect": "stylize.dropShadow", "params": shadow}));
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let live = RenderOptions { interacting: true, ..opts.clone() };
    let frame = |r: &mut Renderer, s: &Session, o: &RenderOptions| r.render(&s.doc().unwrap().doc, 400, 300, Affine::IDENTITY, o).pixels;
    let mut r = Renderer::new();
    let before = frame(&mut r, &s, &opts);
    let old = cms::active_settings();
    s.execute("edit.colorSettings", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    let fresh = frame(&mut Renderer::new(), &s, &opts);
    assert!(fresh != before, "the new profile changes the frame");
    assert!(frame(&mut r, &s, &live) == fresh, "while interacting");
    assert!(frame(&mut r, &s, &opts) == fresh, "after it");
    cms::set_active(&old).unwrap();
}

/// Pattern tiles follow the Color Settings: a fill of a pattern in a CMYK color is drawn through
/// the new working CMYK profile in the next frame, as a renderer on a new thread (with no tiles of
/// its own yet) draws it.
#[test]
fn pattern_tiles_draw_through_new_color_settings() {
    if !in_own_process("color_settings::pattern_tiles_draw_through_new_color_settings") {
        return;
    }
    use craft_geom::Rect;
    use craft_geom::shapes::rectangle;
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_doc::{Appearance, Document, Node};
    let _g = settings();
    let old = cms::active_settings();
    let mut d = Document::new(200.0, 100.0);
    let cyan = Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = Node::path(d.alloc_id(), rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), cyan);
    let mut def = PatternDef::new("Checks", vec![Arc::new(square)]);
    def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    d.patterns.push(def);
    let checks = Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0);
    let filled = Node::path(d.alloc_id(), rectangle(Rect::new(10.0, 10.0, 190.0, 90.0)), checks);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, filled).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let frame = |r: &mut Renderer, d: &Document| r.render(d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let mut r = Renderer::new();
    let before = frame(&mut r, &d);
    session().execute("edit.colorSettings", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    let warm = frame(&mut r, &d);
    let fresh = std::thread::scope(|t| t.spawn(|| frame(&mut Renderer::new(), &d)).join().unwrap());
    cms::set_active(&old).unwrap();
    assert!(fresh != before, "the new profile changes the frame");
    assert!(warm == fresh, "drawn as a renderer with no tiles draws it");
}

/// Live objects follow the Color Settings: in the next frame, a blend of an RGB red and a CMYK cyan,
/// the same blend in an envelope, an envelope that distorts the appearance of a CMYK cyan rectangle
/// with Revolve, and a gradient mesh in CMYK colors draw through the new working CMYK profile, and
/// so do the blend and the mesh with a drop shadow.
#[test]
fn live_objects_draw_through_new_color_settings() {
    if !in_own_process("color_settings::live_objects_draw_through_new_color_settings") {
        return;
    }
    let _g = settings();
    let old = cms::active_settings();
    let cyan = json!({"c": 100, "m": 0, "y": 0, "k": 0});
    let blend = |s: &mut Session| {
        let a = rect(s, 20.0, 40.0, 60.0, 120.0);
        exec(s, "paint.setFill", json!({"ids": [a.0], "color": "#ff0000"}));
        let b = rect(s, 300.0, 40.0, 60.0, 120.0);
        exec(s, "paint.setFill", json!({"ids": [b.0], "color": cyan}));
        id_of(&exec(s, "object.blend.make", json!({"ids": [a.0, b.0], "steps": 5})))
    };
    let mut blended = session();
    blend(&mut blended);
    let mut enveloped = session();
    let b = blend(&mut enveloped);
    exec(&mut enveloped, "object.envelope.makeWithWarp", json!({"ids": [b.0], "style": "arc", "bend": 30}));
    let mut revolved = session();
    let profile = rect(&mut revolved, 150.0, 60.0, 60.0, 120.0);
    exec(&mut revolved, "paint.setFill", json!({"ids": [profile.0], "color": cyan}));
    exec(&mut revolved, "effect.apply", json!({"ids": [profile.0], "effect": "threeD.revolve"}));
    let e = id_of(&exec(&mut revolved, "object.envelope.makeWithWarp", json!({"ids": [profile.0], "style": "arc", "bend": 30})));
    select(&mut revolved, &[e]);
    exec(&mut revolved, "object.envelope.options", json!({"distortAppearance": true}));
    let mesh = |s: &mut Session| {
        let m = rect(s, 20.0, 20.0, 360.0, 260.0);
        exec(s, "paint.setFill", json!({"ids": [m.0], "color": cyan}));
        exec(s, "object.mesh.create", json!({"ids": [m.0], "rows": 2, "cols": 2}));
        exec(s, "object.mesh.setPointColor", json!({"id": m.0, "index": 4, "color": {"c": 0, "m": 100, "y": 0, "k": 0}}));
        m
    };
    let mut meshed = session();
    mesh(&mut meshed);
    let shadow = json!({"x": 4, "y": 4, "blur": 1, "opacity": 100});
    let mut shadowed_blend = session();
    let b = blend(&mut shadowed_blend);
    exec(&mut shadowed_blend, "effect.apply", json!({"ids": [b.0], "effect": "stylize.dropShadow", "params": shadow}));
    let mut shadowed_mesh = session();
    let m = mesh(&mut shadowed_mesh);
    exec(&mut shadowed_mesh, "effect.apply", json!({"ids": [m.0], "effect": "stylize.dropShadow", "params": shadow}));
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let frame = |r: &mut Renderer, s: &Session| r.render(&s.doc().unwrap().doc, 400, 300, Affine::IDENTITY, &opts).pixels;
    for (what, mut s) in [
        ("the blend", blended),
        ("the envelope", enveloped),
        ("the revolved rectangle", revolved),
        ("the mesh", meshed),
        ("the blend with a drop shadow", shadowed_blend),
        ("the mesh with a drop shadow", shadowed_mesh),
    ] {
        let mut r = Renderer::new();
        let before = frame(&mut r, &s);
        s.execute("edit.colorSettings", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        let fresh = frame(&mut Renderer::new(), &s);
        let warm = frame(&mut r, &s);
        cms::set_active(&old).unwrap();
        assert!(fresh != before, "{what}: the new profile changes the frame");
        assert!(warm == fresh, "{what}: drawn as a new renderer draws it");
    }
}

/// The art drawn for 3D effects and color adjustments follows the Color Settings: in the next
/// frame, a CMYK cyan rectangle with Revolve, with Extrude & Bevel, with Inflate, with Rotate, with
/// Brightness/Contrast, and a group holding it with Brightness/Contrast, draw through the new
/// working CMYK profile.
#[test]
fn effect_art_draws_through_new_color_settings() {
    if !in_own_process("color_settings::effect_art_draws_through_new_color_settings") {
        return;
    }
    let _g = settings();
    let old = cms::active_settings();
    let cyan = json!({"c": 100, "m": 0, "y": 0, "k": 0});
    let brighter = json!({"brightness": 30});
    let cases = [
        ("the revolved rectangle", "threeD.revolve", json!({}), false),
        ("the extruded rectangle", "threeD.extrude", json!({}), false),
        ("the inflated rectangle", "threeD.inflate", json!({}), false),
        ("the rotated rectangle", "threeD.rotate", json!({}), false),
        ("the adjusted rectangle", "adjust.brightnessContrast", brighter.clone(), false),
        ("the adjusted group", "adjust.brightnessContrast", brighter, true),
    ];
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let frame = |r: &mut Renderer, s: &Session| r.render(&s.doc().unwrap().doc, 400, 300, Affine::IDENTITY, &opts).pixels;
    for (what, effect, params, grouped) in cases {
        let mut s = session();
        let shape = rect(&mut s, 150.0, 60.0, 60.0, 120.0);
        exec(&mut s, "paint.setFill", json!({"ids": [shape.0], "color": cyan}));
        let target = if grouped { id_of(&exec(&mut s, "object.group", json!({"ids": [shape.0]}))) } else { shape };
        exec(&mut s, "effect.apply", json!({"ids": [target.0], "effect": effect, "params": params}));
        let mut r = Renderer::new();
        let before = frame(&mut r, &s);
        s.execute("edit.colorSettings", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        let fresh = frame(&mut Renderer::new(), &s);
        let warm = frame(&mut r, &s);
        cms::set_active(&old).unwrap();
        assert!(fresh != before, "{what}: the new profile changes the frame");
        assert!(warm == fresh, "{what}: drawn as a new renderer draws it");
    }
}

/// #2276: with a working RGB space other than sRGB, the Eyedropper takes an image's sRGB pixel
/// into the working space, so the sampled fill shows as the pixel it was picked from.
#[test]
fn the_eyedropper_takes_an_image_pixel_into_the_working_rgb_space() {
    if !in_own_process("color_settings::the_eyedropper_takes_an_image_pixel_into_the_working_rgb_space") {
        return;
    }
    use vectorcraft_color::Color;
    use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeKind};
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let _g = settings();
    let old = cms::active_settings();
    let mut s = session();
    let img = image::RgbaImage::from_raw(1, 1, vec![83, 170, 223, 255]).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    s.edit("Place", |d, _| {
        d.images.insert("px".into(), ImageBlob::png(png));
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let xf = Affine::translate((300.0, 0.0)) * Affine::scale(100.0);
        let im = ImageObject { key: "px".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        d.insert(Some(l), 0, Node::new(id, NodeKind::Image(Box::new(im)))).map_err(|e| vectorcraft_engine::EngineError::Other(e.to_string()))
    })
    .unwrap();
    let dst = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    s.execute("edit.colorSettings", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
    s.select_tool("eyedropper", ViewInfo::default()).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 350.0, 50.0), ViewInfo::default()).unwrap();
    let got = s.doc().unwrap().doc.node(dst).unwrap().appearance.fill_paint().color();
    let shown = got.map(|c| c.to_rgba8(1.0));
    cms::set_active(&old).unwrap();
    assert!(matches!(got, Some(Color::Rgb { .. })), "{got:?}");
    let [r, g, b, _] = shown.unwrap_or_default();
    assert!(r.abs_diff(83) <= 1 && g.abs_diff(170) <= 1 && b.abs_diff(223) <= 1, "{shown:?} for 83/170/223");
}

/// With a working RGB space other than sRGB, a freeform gradient of RGB points expands to mesh
/// points with the points' own RGB values, and points in different models expand to mesh points
/// that show the colors the gradient shows there.
#[test]
fn a_freeform_gradient_expands_with_its_rgb_values_in_the_working_rgb_space() {
    if !in_own_process("color_settings::a_freeform_gradient_expands_with_its_rgb_values_in_the_working_rgb_space") {
        return;
    }
    use craft_geom::Rect;
    use vectorcraft_color::freeform::spread_scale;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::NodeKind;
    let _g = settings();
    let old = cms::active_settings();
    cms::set_active(&cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..old.clone() }).unwrap();
    // Each mesh point's color, the display color it shows and the display color the gradient
    // shows at its place.
    let expand = |colors: [serde_json::Value; 4]| {
        let mut s = session();
        let id = rect(&mut s, 20.0, 20.0, 160.0, 160.0);
        select(&mut s, &[id]);
        exec(&mut s, "paint.setFill", json!({"gradient": {"kind": "freeform"}}));
        exec(&mut s, "paint.setStroke", json!({"none": true}));
        for (i, c) in colors.into_iter().enumerate() {
            exec(&mut s, "paint.freeform.setPoint", json!({"index": i, "color": c, "stroke": false}));
        }
        let b = Rect::new(20.0, 20.0, 180.0, 180.0);
        let field = match s.doc().unwrap().doc.node(id).map(|n| n.appearance.fill_paint()) {
            Some(Paint::Gradient(g)) => g.freeform_on(b).field(spread_scale(b)),
            p => panic!("a gradient fill: {p:?}"),
        };
        exec(&mut s, "object.expand", json!({}));
        let d = &s.doc().unwrap();
        let mesh = d.selection.objects.first().and_then(|id| d.doc.node(*id)).map(|n| n.kind.clone());
        let Some(NodeKind::Mesh(m)) = mesh else { panic!("a mesh: {mesh:?}") };
        m.points.iter().map(|p| (p.color, p.color.to_rgb(), field.sample(p.p).0)).collect::<Vec<_>>()
    };
    let rgb = expand([json!("#3399e6"), json!("#3399e6"), json!("#3399e6"), json!("#3399e6")]);
    let mixed = expand([json!("#3399e6"), json!("#3399e6"), json!({"gray": 0.5}), json!({"gray": 0.5})]);
    cms::set_active(&old).unwrap();
    let want = Color::rgb8(0x33, 0x99, 0xe6);
    for (c, ..) in &rgb {
        let (Color::Rgb { r, g, b }, Color::Rgb { r: r2, g: g2, b: b2 }) = (*c, want) else { panic!("an RGB point: {c:?}") };
        assert!((r - r2).abs() < 1e-5 && (g - g2).abs() < 1e-5 && (b - b2).abs() < 1e-5, "{c:?} for {want:?}");
    }
    for (c, shown, field) in &mixed {
        let close = shown.iter().zip(field).all(|(a, b)| (a - b).abs() < 2.0 / 255.0);
        assert!(matches!(c, Color::Rgb { .. }) && close, "{c:?} shows {shown:?} for {field:?}");
    }
}

/// With a working RGB space other than sRGB, RGB freeform points mix in that space on the canvas
/// and in a writer, as Object > Expand mixes them.
#[test]
fn freeform_rgb_points_mix_in_the_working_rgb_space() {
    if !in_own_process("color_settings::freeform_rgb_points_mix_in_the_working_rgb_space") {
        return;
    }
    use craft_geom::{Point, Rect, shapes};
    use vectorcraft_color::freeform::spread_scale;
    use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, Document, Node};
    let _g = settings();
    let old = cms::active_settings();
    cms::set_active(&cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..old.clone() }).unwrap();
    let box_ = Rect::new(0.0, 0.0, 100.0, 100.0);
    let (a, b) = (Color::rgb(0.9, 0.1, 0.1), Color::rgb(0.1, 0.2, 0.9));
    let p = |x, c| FreeformPoint::new(Point::new(x, 50.5), c);
    let f = Freeform { points: vec![p(20.5, a), p(80.5, b)], ..Default::default() };
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
    g.freeform = Some(f.clone());
    let mut d = Document::new(100.0, 100.0);
    let id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, Node::path(id, shapes::rectangle(box_), Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0)))
        .unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let canvas = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 50);
    let svg = vectorcraft_svg::export_full(&d, &vectorcraft_svg::ExportOptions::default(), None).svg;
    let data = svg.split("data:image/png;base64,").nth(1).unwrap().split('"').next().unwrap();
    let png = craft_image_codecs::decode(&vectorcraft_testkit::format::base64_decode(data).unwrap())
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    let written = png.get_pixel(png.width() / 2, png.height() / 2).0;
    let want = Color::rgb(0.5, 0.15, 0.5).to_rgba8(1.0);
    let display = f.field(spread_scale(box_)).sample(Point::new(50.5, 50.5)).0.map(|v| (v * 255.0).round() as u8);
    cms::set_active(&old).unwrap();
    let near = |got: [u8; 4]| got.iter().zip(want).take(3).all(|(g, w)| g.abs_diff(w) <= 3);
    assert!(near(canvas), "canvas: {canvas:?} vs {want:?}");
    assert!(near(written), "SVG: {written:?} vs {want:?}");
    assert!(display.iter().zip(want).any(|(g, w)| g.abs_diff(w) > 8), "the display mix differs: {display:?} vs {want:?}");
}

/// Loading a new file of the working RGB profile (named after its description, as before) takes
/// effect at once: CMYK colors convert into the new file and the canvas redraws, without choosing
/// the working spaces again.
#[test]
fn loading_the_working_rgb_profile_again_takes_effect_at_once() {
    if !in_own_process("color_settings::loading_the_working_rgb_profile_again_takes_effect_at_once") {
        return;
    }
    let _g = settings();
    let old = cms::active_settings();
    // A built-in RGB profile's file renamed `name`: padded with spaces, which names drop.
    let renamed = |builtin: &str, name: &str| {
        let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
        let mut bytes = cms::icc_bytes(builtin).unwrap().to_vec();
        let (from, to) = (utf16(builtin), utf16(&format!("{name:<width$}", width = builtin.len())));
        let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
        bytes[at..at + to.len()].copy_from_slice(&to);
        bytes
    };
    let name = "Reload RGB";
    let dir = vectorcraft_testkit::TempDir::new("reload-working-rgb");
    let load = |s: &mut Session, builtin: &str| {
        let path = dir.join(format!("{}.icc", builtin.len()));
        std::fs::write(&path, renamed(builtin, name)).unwrap();
        let r = s.execute("color.loadProfile", &json!({"path": path.to_str().unwrap()})).unwrap();
        assert_eq!(r["name"], name);
    };
    let cmyk = cms::register_icc(&cms::icc_bytes(cms::GENERIC_CMYK).unwrap(), Some("Reload Working CMYK".into())).unwrap().name;
    let cyan = [1.0, 0.0, 0.0, 0.0];
    let convert = || cms::active().cmyk_to_rgb(cyan, old.intent);
    let mut s = session();
    load(&mut s, cms::DISPLAY_P3);
    s.execute("edit.colorSettings", &json!({"rgb": name, "cmyk": cmyk})).unwrap();
    let in_p3 = convert();
    let revision = s.doc().unwrap().revision;
    load(&mut s, cms::PROPHOTO_RGB);
    let after = convert();
    let redrawn = s.doc().unwrap().revision > revision;
    // What a CMYK profile loaded afresh gives in the new file.
    let fresh = cms::register_icc(&cms::icc_bytes(cms::GENERIC_CMYK).unwrap(), Some("Reload Working CMYK 2".into())).unwrap().name;
    let want = cms::Cms::new(&cms::ColorSettings { cmyk: fresh, ..cms::active_settings() }).unwrap().cmyk_to_rgb(cyan, old.intent);
    cms::set_active(&old).unwrap();
    assert!(in_p3.iter().zip(want).any(|(a, b)| (a - b).abs() > 0.05), "Display P3 {in_p3:?} vs ProPhoto {want:?}");
    assert!(after.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-4), "after the reload {after:?}, want {want:?}");
    assert!(redrawn, "the canvas redraws");
}

/// Loading a new file of the CMYK profile View → Proof Setup targets, or removing that profile,
/// gives the documents new revisions, as a working space's new file does; loading or removing
/// another profile does not.
#[test]
fn loading_or_removing_the_proof_profile_redraws() {
    if !in_own_process("color_settings::loading_or_removing_the_proof_profile_redraws") {
        return;
    }
    let _g = settings();
    // A built-in CMYK profile's file renamed `name`: padded with spaces, which names drop.
    let renamed = |builtin: &str, name: &str| {
        let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
        let mut bytes = cms::icc_bytes(builtin).unwrap().to_vec();
        let (from, to) = (utf16(builtin), utf16(&format!("{name:<width$}", width = builtin.len())));
        let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
        bytes[at..at + to.len()].copy_from_slice(&to);
        bytes
    };
    let dir = fresh_dir("reload-proof-cmyk");
    std::fs::create_dir_all(&dir).unwrap();
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    let load = |s: &mut Session, name: &str| {
        let path = dir.join(format!("{}.icc", name.len()));
        std::fs::write(&path, renamed(cms::GENERIC_CMYK, name)).unwrap();
        let r = s.execute("color.loadProfile", &json!({"path": path.to_str().unwrap()})).unwrap();
        assert_eq!(r["name"], name);
        s.doc().unwrap().revision
    };
    let (proofed, other) = ("Reload Proof CMYK", "Reload Other CMYK 2");
    let _view = ProofReset([proofed, other]);
    let mut s = session();
    load(&mut s, proofed);
    load(&mut s, other);
    exec(&mut s, "view.proofSetup", json!({"target": format!("cmyk:{proofed}"), "proof": true}));
    let revision = s.doc().unwrap().revision;
    assert_eq!(load(&mut s, other), revision, "another profile's file");
    let reloaded = load(&mut s, proofed);
    assert!(reloaded > revision, "the proof profile's file");
    exec(&mut s, "color.removeProfile", json!({"name": other}));
    assert_eq!(s.doc().unwrap().revision, reloaded, "another profile removed");
    exec(&mut s, "color.removeProfile", json!({"name": proofed}));
    assert!(s.doc().unwrap().revision > reloaded, "the proof profile removed");
}

/// Sets the default proof view and unregisters the profiles when dropped, also after a failed
/// assertion.
struct ProofReset([&'static str; 2]);

impl Drop for ProofReset {
    fn drop(&mut self) {
        vectorcraft_render::proof::set_view(Default::default());
        for name in self.0 {
            cms::unregister_icc(name);
        }
    }
}

/// A folder of its own for the test `tag`, empty, removed when dropped.
fn fresh_dir(tag: &str) -> vectorcraft_testkit::TempDir {
    vectorcraft_testkit::TempDir::new(&format!("color-settings-{tag}"))
}

/// An ICC file of an RGB profile named `name` (a built-in one with its description replaced by a
/// name of the same length).
#[allow(clippy::unwrap_used, reason = "a test helper: a missing built-in profile fails the test")]
fn icc_named(name: &str) -> Vec<u8> {
    icc_profile_named(cms::DISPLAY_P3, name).unwrap()
}

fn icc_profile_named(builtin: &str, name: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    assert!(name.len() <= builtin.len());
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    let mut bytes = cms::icc_bytes(builtin)?.to_vec();
    let (from, to) = (utf16(builtin), utf16(&format!("{name:<width$}", width = builtin.len())));
    let at = bytes.windows(from.len()).position(|w| w == from).ok_or("built-in profile description was not found")?;
    bytes[at..at + to.len()].copy_from_slice(&to);
    Ok(bytes)
}

/// Puts the default Color Settings back, unregisters `profile` and deletes `paths` when dropped,
/// also after a failed assertion, so the next test starts from the defaults.
struct ColorSettingsReset {
    profile: Option<&'static str>,
    paths: Vec<std::path::PathBuf>,
}

impl Drop for ColorSettingsReset {
    /// The defaults back, the profile unregistered and the paths deleted.
    fn drop(&mut self) {
        let _ = cms::set_active(&cms::ColorSettings::default());
        if let Some(name) = self.profile {
            cms::unregister_icc(name);
        }
        for path in &self.paths {
            let _ = std::fs::remove_dir_all(path).or_else(|_| std::fs::remove_file(path));
        }
    }
}

#[test]
fn rejecting_an_rgb_replacement_keeps_the_working_cmyk_profile() -> Result<(), Box<dyn std::error::Error>> {
    if !in_own_process("color_settings::rejecting_an_rgb_replacement_keeps_the_working_cmyk_profile") {
        return Ok(());
    }
    rejected_working_profile_replacement("cmyk", cms::GENERIC_CMYK, cms::DISPLAY_P3)
}

#[test]
fn rejecting_a_cmyk_replacement_keeps_the_working_rgb_profile() -> Result<(), Box<dyn std::error::Error>> {
    if !in_own_process("color_settings::rejecting_a_cmyk_replacement_keeps_the_working_rgb_profile") {
        return Ok(());
    }
    rejected_working_profile_replacement("rgb", cms::DISPLAY_P3, cms::GENERIC_CMYK)
}

fn rejected_working_profile_replacement(space: &str, original: &str, replacement: &str) -> Result<(), Box<dyn std::error::Error>> {
    const NAME: &str = "Keep-ICC";
    let _g = restored_settings();
    let _reset = ColorSettingsReset { profile: Some(NAME), paths: vec![] };
    let dir = vectorcraft_testkit::TempDir::new("keep-working-profile");
    let store = dir.join("profiles");
    let path = dir.join("candidate.icc");
    let mut s = session();
    s.attach_profile_store(store.clone());
    let bytes = icc_profile_named(original, NAME)?;
    std::fs::write(&path, &bytes)?;
    let params = json!({"path": path});
    let loaded = s.execute("color.loadProfile", &params)?;
    assert_eq!(loaded["name"], NAME);
    assert_eq!(loaded["remembered"].as_bool(), Some(true));
    s.execute("edit.colorSettings", &json!({space: NAME}))?;
    let before = cms::working_settings();
    let saved = std::fs::read_dir(&store)?.next().ok_or("profile store was empty")??.path();
    let generation = cms::profiles_generation();

    std::fs::write(&path, icc_profile_named(replacement, NAME)?)?;
    assert!(s.execute("color.loadProfile", &params).is_err());
    assert_eq!(cms::working_settings(), before);
    assert!(cms::icc_bytes(NAME)?.as_ref() == bytes, "registered profile changed");
    assert_eq!(std::fs::metadata(&saved)?.len(), bytes.len() as u64);
    assert!(std::fs::read(saved)? == bytes, "saved profile changed");
    assert_eq!(cms::profiles_generation(), generation, "profile caches were invalidated");
    Ok(())
}

/// #6335: Edit › Color Settings come back in the next session: the working spaces (a loaded
/// profile among them, registered again by the profile store first), the intent and black point
/// compensation. A session nobody attached a file to keeps nothing, and nothing is written before
/// the settings change.
#[test]
fn color_settings_come_back_in_the_next_session() {
    if !in_own_process("color_settings::color_settings_come_back_in_the_next_session") {
        return;
    }
    let _g = settings();
    let root = fresh_dir("color-settings");
    let (profiles, file) = (root.join("Color Profiles"), root.join("Color Settings.json"));
    let loaded = "StoreRGB-6";
    let icc_dir = vectorcraft_testkit::TempDir::new("store-color-settings");
    let icc = icc_dir.join("loaded.icc");
    let _reset = ColorSettingsReset { profile: Some(loaded), paths: vec![root.clone(), icc.clone()] };
    std::fs::write(&icc, icc_named(loaded)).unwrap();

    let mut a = Session::new();
    a.attach_profile_store(profiles.clone());
    a.attach_color_settings(file.clone());
    a.execute("color.loadProfile", &json!({"path": icc.to_str().unwrap()})).unwrap();
    a.execute("edit.colorSettings", &json!({})).unwrap();
    assert!(!file.exists(), "nothing to keep before the settings change");
    a.execute("edit.colorSettings", &json!({"rgb": loaded, "cmyk": cms::DEVICE_CMYK, "intent": "perceptual", "bpc": false})).unwrap();
    let chosen = cms::ColorSettings {
        rgb: loaded.into(),
        cmyk: cms::DEVICE_CMYK.into(),
        intent: cms::Intent::Perceptual,
        bpc: false,
        ..cms::ColorSettings::default()
    };
    assert_eq!(cms::active_settings(), chosen);

    // The next start begins with the defaults and without the loaded profile, which the profile
    // store registers again before the settings name it.
    cms::set_active(&cms::ColorSettings::default()).unwrap();
    assert!(cms::unregister_icc(loaded));
    let mut b = Session::new();
    b.attach_profile_store(profiles);
    b.attach_color_settings(file.clone());
    assert_eq!(cms::active_settings(), chosen, "the saved settings are the active ones again");

    // Without a file, a change is kept only for the process.
    let mut c = Session::new();
    c.execute("edit.colorSettings", &json!({"bpc": true})).unwrap();
    let saved: cms::ColorSettings = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved, chosen, "the file is left alone");
}

/// A script reads the Color Settings but cannot change them: they are the app's, kept in its file,
/// and undoing or rolling back the run would leave them changed.
#[test]
fn a_script_reads_the_color_settings_but_does_not_change_them() {
    if !in_own_process("color_settings::a_script_reads_the_color_settings_but_does_not_change_them") {
        return;
    }
    let _g = restored_settings();
    let dir = vectorcraft_testkit::TempDir::new("color-settings-script");
    let file = dir.join("Color Settings.json");
    let mut s = session();
    s.attach_color_settings(file.clone());
    let before = cms::working_settings();
    let change = json!({"command": "edit.colorSettings", "params": {"bpc": !before.bpc}});
    let square = json!({"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 10, "height": 10}});
    let files = json!({"command": "action.batch", "params": {"commands": [square, change]}});
    // A step saved by an older version can hold a null, which reads as a setting left out, and a key
    // that is no setting, which is left alone.
    let reads = json!({"command": "edit.colorSettings", "params": {"bpc": null, "profiles": []}});
    let mixed = json!({"command": "edit.colorSettings", "params": {"profiles": [], "bpc": !before.bpc}});
    let actions = json!([
        {"set": "Set", "name": "Step", "steps": [square, change]},
        {"set": "Set", "name": "Files", "steps": [files]},
        {"set": "Set", "name": "Mixed", "steps": [mixed]},
        {"set": "Set", "name": "Reads", "steps": [reads]}
    ]);
    let source = format!(
        "vc.log(vc.run('edit.colorSettings', {{}}).bpc);\
         function t(f) {{ try {{ f(); vc.log('ran'); }} catch (e) {{ vc.log(e.message); }} }}\
         t(function () {{ vc.run('edit.colorSettings', {}); }});\
         t(function () {{ app.doScript('Step', 'Set'); }});\
         t(function () {{ app.doScript('Files', 'Set'); }});\
         t(function () {{ app.doScript('Mixed', 'Set'); }});\
         t(function () {{ app.doScript('Reads', 'Set'); }});",
        change["params"]
    );
    let art = s.doc().unwrap().doc.clone();
    let r = exec(&mut s, "script.run", json!({"source": source, "name": "t.js", "actions": actions}));
    let expected = json!([
        before.bpc,
        "a script cannot run `edit.colorSettings`",
        "step 2 of “Step” runs `edit.colorSettings`, which a script cannot run",
        "step 1.2 of “Files” runs `edit.colorSettings`, which a script cannot run",
        "step 1 of “Mixed” runs `edit.colorSettings`, which a script cannot run",
        "ran"
    ]);
    assert_eq!(r["log"], expected);
    assert_eq!(s.doc().unwrap().doc.layers, art.layers, "no step of the action ran");
    assert_eq!(cms::working_settings(), before);
    assert!(!file.exists(), "nothing was saved");
    exec(&mut s, "edit.colorSettings", json!({"bpc": !before.bpc}));
    assert!(file.exists() && cms::working_settings().bpc != before.bpc, "a person's change is saved");
}

/// #6335: saved Color Settings that can't be used (a profile that is gone, a damaged or oversized
/// file) leave the defaults and the file as it is; the next change writes over it.
#[test]
fn saved_color_settings_that_cannot_be_used_leave_the_defaults() {
    if !in_own_process("color_settings::saved_color_settings_that_cannot_be_used_leave_the_defaults") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("color-settings-bad");
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    let file = dir.join("Color Settings.json");
    std::fs::create_dir_all(&dir).unwrap();
    let gone = json!({"rgb": cms::SRGB, "cmyk": "A Profile That Is Gone", "intent": "perceptual", "bpc": false}).to_string().into_bytes();
    let oversized = vec![b' '; MAX_PRESET_FILE as usize + 1];
    for bytes in [gone, b"not json".to_vec(), oversized] {
        cms::set_active(&cms::ColorSettings::default()).unwrap();
        std::fs::write(&file, &bytes).unwrap();
        let mut s = Session::new();
        s.attach_color_settings(file.clone());
        assert_eq!(cms::active_settings(), cms::ColorSettings::default());
        assert_eq!(std::fs::read(&file).unwrap(), bytes, "left as it is");
        s.execute("edit.colorSettings", &json!({"bpc": false})).unwrap();
        let saved: cms::ColorSettings = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert!(!saved.bpc && saved.cmyk == cms::GENERIC_CMYK, "written over by the next change: {saved:?}");
    }
}

/// With a working RGB space other than sRGB, `color.contrast` writes the background in working RGB,
/// the form `against` takes: a given brown comes back as it was given, and the background read
/// behind the selection, given back, answers the same ratio.
#[test]
fn contrast_writes_the_background_as_against_takes_it_with_another_working_space() {
    if !in_own_process("color_settings::contrast_writes_the_background_as_against_takes_it_with_another_working_space") {
        return;
    }
    let _g = restored_settings();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    let given = s.execute("color.contrast", &json!({"color": "#000000", "against": "#806040"}));
    exec(&mut s, "file.new", json!({"width": 200, "height": 200}));
    exec(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 80.3, "height": 160}));
    exec(&mut s, "paint.setFill", json!({"color": "#2050a0"}));
    exec(&mut s, "object.lock", json!({}));
    exec(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100}));
    exec(&mut s, "paint.setFill", json!({"color": "#808080"}));
    let below = s.execute("color.contrast", &json!({}));
    let again = below.as_ref().ok().and_then(|b| s.execute("color.contrast", &json!({"against": b["against"].clone()})).ok());
    let given = given.unwrap();
    assert_eq!(given["against"], "#806040", "{given}");
    let (below, again) = (below.unwrap(), again.unwrap());
    assert_eq!(below["against"], again["against"], "{below} {again}");
    assert!((below["ratio"].as_f64().unwrap() - again["ratio"].as_f64().unwrap()).abs() < 1e-9, "{below} {again}");
}

/// View › Proof Setup › Customize's Preserve CMYK Numbers proofs each color from its own inks:
/// with Device CMYK as the working space, C50 M50 Y50 and K50 show as the same gray, and on
/// VectorCraft Generic CMYK they print, and so proof, as different grays; a pattern's tile art
/// proofs the same way. Without it the proof starts from the drawn pixels, which are the same.
#[test]
fn preserve_cmyk_numbers_proofs_each_color_from_its_inks() {
    if !in_own_process("color_settings::preserve_cmyk_numbers_proofs_each_color_from_its_inks") {
        return;
    }
    let _g = restored_settings();
    let mut s = session();
    s.execute("edit.colorSettings", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    let k50 = json!({"c": 0, "m": 0, "y": 0, "k": 50});
    let cmy = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    exec(&mut s, "paint.setFill", json!({"ids": [cmy.0], "color": {"c": 50, "m": 50, "y": 50, "k": 0}}));
    let k = rect(&mut s, 100.0, 0.0, 100.0, 100.0);
    exec(&mut s, "paint.setFill", json!({"ids": [k.0], "color": k50}));
    // A pattern whose tile is all K50, filling a band below the squares.
    let tile = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [tile.0], "color": k50}));
    exec(&mut s, "object.pattern.make", json!({"ids": [tile.0], "name": "K50 Tile", "edit": false}));
    let band = rect(&mut s, 0.0, 130.0, 200.0, 40.0);
    exec(&mut s, "paint.setFill", json!({"ids": [band.0], "swatch": "K50 Tile"}));
    let proof = |preserve_numbers| vectorcraft_render::proof::ProofSetup {
        target: vectorcraft_render::proof::ProofTarget::Cmyk(cms::GENERIC_CMYK.into()),
        preserve_numbers,
        ..Default::default()
    };
    let doc = s.doc().unwrap().doc.clone();
    let pixel = |px: &[u8], x: usize, y: usize| [px[(y * 200 + x) * 4], px[(y * 200 + x) * 4 + 1], px[(y * 200 + x) * 4 + 2]];
    // The pixels at the centers of the two squares and in the patterned band.
    let shown = |proof: Option<vectorcraft_render::proof::ProofSetup>| {
        let opts = RenderOptions { proof, background: Some([255, 255, 255, 255]), ..Default::default() };
        let px = Renderer::new().render(&doc, 200, 200, Affine::IDENTITY, &opts).pixels;
        (pixel(&px, 50, 50), pixel(&px, 150, 50), pixel(&px, 55, 155))
    };
    let (a, b, _) = shown(None);
    let (pa, pb, _) = shown(Some(proof(false)));
    let (ca, cb, cp) = shown(Some(proof(true)));
    let want = |c: Color| cms::active().proof_color(&c, &proof(true)).map(|v| (v * 255.0).round() as i32);
    let cmy_want = want(Color::cmyk(0.5, 0.5, 0.5, 0.0));
    let k_want = want(Color::cmyk(0.0, 0.0, 0.0, 0.5));
    // With Simulate Paper Color the art sits on the device's paper, not on white.
    let paper = vectorcraft_render::proof::ProofSetup { simulate_paper: true, ..proof(true) };
    let tint = cms::active().proof_srgb([1.0; 3], &paper).map(|v| (v * 255.0).round() as i32);
    let opts = RenderOptions { proof: Some(paper), background: Some([255, 255, 255, 255]), ..Default::default() };
    let bare = pixel(&Renderer::new().render(&doc, 200, 200, Affine::IDENTITY, &opts).pixels, 50, 115);
    assert_eq!(a, b, "the two builds show as one gray in Device CMYK");
    assert_eq!(pa, pb, "proofed from the pixels, they stay one gray");
    assert!(ca != cb, "proofed from their inks, they print differently: {ca:?} vs {cb:?}");
    let near = |got: [u8; 3], want: [i32; 3]| got.iter().zip(want).all(|(g, w)| (i32::from(*g) - w).abs() <= 2);
    assert!(near(ca, cmy_want) && near(cb, k_want), "{ca:?} {cmy_want:?}, {cb:?} {k_want:?}");
    assert!(near(cp, k_want), "the pattern's tile proofs from its inks: {cp:?} vs {k_want:?}");
    assert!(tint != [255; 3] && near(bare, tint), "the bare page shows the paper: {bare:?} vs {tint:?}");
}

/// With Preserve CMYK Numbers, an image in an opacity mask keeps its pixels as they are, so the
/// mask covers the same in a pattern's tile as outside one.
#[test]
fn preserve_cmyk_numbers_leaves_mask_images_in_pattern_tiles_as_they_are() {
    if !in_own_process("color_settings::preserve_cmyk_numbers_leaves_mask_images_in_pattern_tiles_as_they_are") {
        return;
    }
    let _g = restored_settings();
    let mut s = session();
    // A K100 square masked by a blue image, the same at (0, 0) and as a pattern's tile.
    let masked = |s: &mut Session, x: f64| {
        let obj = rect(s, x, 0.0, 20.0, 20.0);
        exec(s, "paint.setFill", json!({"ids": [obj.0], "color": {"c": 0, "m": 0, "y": 0, "k": 100}}));
        let blue = rect(s, x, 0.0, 20.0, 20.0);
        exec(s, "paint.setFill", json!({"ids": [blue.0], "color": "#0000ff"}));
        select(s, &[blue]);
        exec(s, "object.rasterize", json!({"ppi": 72}));
        let image = s.doc().unwrap().selection.objects[0];
        select(s, &[obj, image]);
        exec(s, "transparency.makeOpacityMask", json!({"clip": true}));
        obj
    };
    masked(&mut s, 0.0);
    let tile = masked(&mut s, 300.0);
    exec(&mut s, "object.pattern.make", json!({"ids": [tile.0], "name": "Masked Tile", "edit": false}));
    let band = rect(&mut s, 0.0, 100.0, 200.0, 40.0);
    exec(&mut s, "paint.setFill", json!({"ids": [band.0], "swatch": "Masked Tile"}));
    // An unmasked K100 square, for the color the masked one covers the page with.
    let solid = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    exec(&mut s, "paint.setFill", json!({"ids": [solid.0], "color": {"c": 0, "m": 0, "y": 0, "k": 100}}));
    let proof = vectorcraft_render::proof::ProofSetup {
        target: vectorcraft_render::proof::ProofTarget::Cmyk(cms::GENERIC_CMYK.into()),
        preserve_numbers: true,
        ..Default::default()
    };
    let doc = s.doc().unwrap().doc.clone();
    let pixel = |px: &[u8], x: usize, y: usize| [px[(y * 200 + x) * 4], px[(y * 200 + x) * 4 + 1], px[(y * 200 + x) * 4 + 2]];
    // The masked square, the middle of a tile (the tiles start at the art's left and top edges,
    // every 20 points), the unmasked square and the bare page.
    let shown = |proof: Option<vectorcraft_render::proof::ProofSetup>| {
        let opts = RenderOptions { proof, background: Some([255, 255, 255, 255]), ..Default::default() };
        let px = Renderer::new().render(&doc, 200, 200, Affine::IDENTITY, &opts).pixels;
        (pixel(&px, 10, 10), pixel(&px, 50, 130), pixel(&px, 110, 10), pixel(&px, 190, 60))
    };
    let (plain, plain_tile, plain_k, plain_page) = shown(None);
    let (proofed, proofed_tile, proofed_k, proofed_page) = shown(Some(proof));
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| (i32::from(*a) - i32::from(b)).abs() <= 2);
    assert!(plain != [255; 3] && near(plain, plain_tile), "the tile shows the masked square: {plain:?} vs {plain_tile:?}");
    assert!(near(proofed, proofed_tile), "the tile's mask covers as the square's does: {proofed:?} vs {proofed_tile:?}");
    // The proof changes the ink's color but not how much of the page the mask lets it cover.
    let channel = |v: [u8; 3], i: usize| f32::from(v[i]);
    let cover = (0..3).map(|i| (channel(plain_page, i) - channel(plain, i)) / (channel(plain_page, i) - channel(plain_k, i))).sum::<f32>() / 3.0;
    assert!(cover > 0.02 && cover < 0.98, "the mask covers part of the square: {cover}");
    let want: [u8; 3] =
        std::array::from_fn(|i| (channel(proofed_page, i) + cover * (channel(proofed_k, i) - channel(proofed_page, i))).round() as u8);
    assert!(near(proofed, want), "the proofed square keeps the mask's coverage: {proofed:?} vs {want:?}");
}

/// Edit › Color Settings' color management policies decide what opening a document tagged with
/// profiles other than the working spaces does with them: Preserve Embedded Profiles keeps them,
/// Off and Preserve Numbers take them off and keep the color numbers, and Convert to Working Space
/// converts the colors into the working spaces, keeping how they look, and takes them off. A
/// document a policy changed opens with unsaved changes, and the open reply names each profile.
/// A profile that is the working space stays, and File › Revert and File › New from Template apply
/// the policies too.
#[test]
fn color_management_policies_keep_take_off_or_convert_a_tagged_profile() {
    if !in_own_process("color_settings::color_management_policies_keep_take_off_or_convert_a_tagged_profile") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policies");
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    std::fs::create_dir_all(&dir).unwrap();
    let tagged = dir.join("tagged.vectorcraft");
    let mut s = session();
    let (blue, ink) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 20.0, 0.0, 10.0, 10.0));
    exec(&mut s, "paint.setFill", json!({"ids": [blue.0], "color": "#3366cc"}));
    exec(&mut s, "paint.setFill", json!({"ids": [ink.0], "color": {"c": 20, "m": 40, "y": 60, "k": 10}}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB, "cmyk": cms::DEVICE_CMYK}));
    // An artboard background, a character style's fill and a freeform gradient swatch, colors
    // outside the art.
    let paper = vectorcraft_color::Color::Rgb { r: 0.9, g: 0.8, b: 0.6 };
    let free = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    select(&mut s, &[free]);
    exec(&mut s, "paint.setFill", json!({"gradient": {"kind": "freeform"}}));
    exec(&mut s, "paint.freeform.setPoint", json!({"index": 0, "color": "#e6cc99", "stroke": false}));
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.artboards[0].color = Some(paper);
        let mut style = vectorcraft_doc::TextStyleDef::new("Inked", Default::default());
        style.attrs.insert("fill".into(), serde_json::to_value(vectorcraft_color::Paint::solid(paper)).unwrap());
        d.char_styles.push(style);
        let paint = d.node(free).unwrap().appearance.fill().unwrap().paint.clone();
        d.swatches.push(vectorcraft_color::Swatch { name: "Free".into(), paint, global: false, spot: false });
    }
    exec(&mut s, "file.saveAs", json!({"path": tagged.to_str().unwrap()}));
    let settings_colors = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let style = serde_json::from_value::<vectorcraft_color::Paint>(d.char_styles[0].attrs["fill"].clone()).unwrap();
        (d.artboards[0].color.unwrap(), style.color().unwrap())
    };
    // The first point of the freeform swatch and of the freeform fill.
    let free_points = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let first = |p: &vectorcraft_color::Paint| match p {
            vectorcraft_color::Paint::Gradient(g) => g.freeform.as_ref().map(|f| f.points[0].color),
            _ => None,
        };
        let swatch = d.swatches.iter().find(|w| w.name == "Free").and_then(|w| first(&w.paint)).unwrap();
        (swatch, first(&d.node(free).unwrap().appearance.fill().unwrap().paint).unwrap())
    };
    let (free0, _) = free_points(&s);
    let fill = |s: &Session, id| s.doc().unwrap().doc.node(id).and_then(|n| n.appearance.fill()).and_then(|f| f.paint.color()).unwrap();
    let (blue0, ink0) = (fill(&s, blue), fill(&s, ink));
    let source = cms::for_document(Some(cms::WIDE_GAMUT_RGB), Some(cms::DEVICE_CMYK));
    let notes = |r: &serde_json::Value| r["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("profile")).count();
    // A session that opened the file under the policies, and the open reply.
    let open = |rgb: &str, cmyk: &str| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": rgb, "cmykPolicy": cmyk}));
        let r = exec(&mut s, "document.open", json!({"path": tagged.to_str().unwrap()}));
        (r, s)
    };

    let (r, kept) = open("preserveEmbedded", "preserveEmbedded");
    assert_eq!(doc_profiles(&kept.doc().unwrap().doc), (Some(cms::WIDE_GAMUT_RGB.into()), Some(cms::DEVICE_CMYK.into())));
    assert_eq!((fill(&kept, blue), fill(&kept, ink), notes(&r)), (blue0, ink0, 0));
    assert!(!kept.doc().unwrap().is_dirty());

    for (rgb, cmyk) in [("off", "off"), ("off", "preserveNumbers")] {
        let (r, off) = open(rgb, cmyk);
        assert_eq!(doc_profiles(&off.doc().unwrap().doc), (None, None), "{cmyk}");
        assert_eq!((fill(&off, blue), fill(&off, ink), notes(&r)), (blue0, ink0, 2), "{cmyk}: the numbers stay");
        assert!(off.doc().unwrap().is_dirty(), "{cmyk}: the document changed");
    }

    let (r, converted) = open("convert", "convert");
    assert_eq!(doc_profiles(&converted.doc().unwrap().doc), (None, None));
    assert_eq!(notes(&r), 2);
    let working = cms::working();
    let (blue1, ink1) = (fill(&converted, blue), fill(&converted, ink));
    assert!(blue1 != blue0 && ink1 != ink0, "the numbers change: {blue1:?} {ink1:?}");
    assert!(cms::delta_e2000(source.lab(&blue0), working.lab(&blue1)) < 1.0, "{blue0:?} → {blue1:?}");
    assert!(cms::delta_e2000(source.lab(&ink0), working.lab(&ink1)) < 3.0, "{ink0:?} → {ink1:?}");
    assert!(converted.doc().unwrap().is_dirty());
    let (board, styled) = settings_colors(&converted);
    assert_eq!(board, styled, "the artboard and the style convert alike");
    assert!(board != paper && cms::delta_e2000(source.lab(&paper), working.lab(&board)) < 1.0, "{paper:?} → {board:?}");
    assert_eq!(settings_colors(&kept), (paper, paper), "kept with the profile");
    let (swatch_point, fill_point) = free_points(&converted);
    assert_eq!(swatch_point, fill_point, "the freeform swatch and fill convert alike");
    assert!(swatch_point != free0 && cms::delta_e2000(source.lab(&free0), working.lab(&swatch_point)) < 1.0, "{free0:?} → {swatch_point:?}");

    // A color mode asked for on open converts the colors the policy converted, through the working
    // spaces, also when the document in front draws through another profile.
    let mut s2 = session();
    exec(&mut s2, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
    exec(&mut s2, "edit.colorSettings", json!({"rgbPolicy": "convert", "cmykPolicy": "convert"}));
    exec(&mut s2, "document.open", json!({"path": tagged.to_str().unwrap(), "colorMode": "cmyk"}));
    let intent = working.settings().intent;
    let want = working.convert(&blue1, cms::Model::Cmyk, intent);
    let got = fill(&s2, blue);
    assert!(cms::delta_e2000(working.lab(&want), working.lab(&got)) < 0.01, "{want:?} vs {got:?}");

    // A profile that is the working space is kept whatever the policy.
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    let (r, same) = open("off", "off");
    assert_eq!(doc_profiles(&same.doc().unwrap().doc), (Some(cms::WIDE_GAMUT_RGB.into()), None));
    assert_eq!(notes(&r), 1);
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB}));

    // File › Revert reads the file again under the policies.
    let (_, mut reverted) = open("preserveEmbedded", "preserveEmbedded");
    exec(&mut reverted, "paint.setFill", json!({"ids": [blue.0], "color": "#ff0000"}));
    exec(&mut reverted, "edit.colorSettings", json!({"cmykPolicy": "preserveNumbers"}));
    let r = exec(&mut reverted, "file.revert", json!({"confirmed": true}));
    assert_eq!(doc_profiles(&reverted.doc().unwrap().doc), (Some(cms::WIDE_GAMUT_RGB.into()), None));
    assert_eq!((fill(&reverted, blue), notes(&r)), (blue0, 1));

    // File › New from Template applies the policies as opening does.
    let mut from_template = session();
    exec(&mut from_template, "edit.colorSettings", json!({"rgbPolicy": "convert", "cmykPolicy": "off"}));
    let r = exec(&mut from_template, "file.newFromTemplate", json!({"path": tagged.to_str().unwrap()}));
    assert_eq!(doc_profiles(&from_template.doc().unwrap().doc), (None, None));
    assert_eq!(notes(&r), 2);
    assert_eq!(fill(&from_template, ink), ink0, "Off keeps the CMYK numbers");
    let blue2 = fill(&from_template, blue);
    assert!(blue2 != blue0 && cms::delta_e2000(source.lab(&blue0), working.lab(&blue2)) < 1.0, "{blue0:?} → {blue2:?}");
    assert!(from_template.doc().unwrap().is_dirty());
}

/// The policies are checked, come back in the reply and in `Color Settings.json`, and a saved file
/// that gives the RGB policy Preserve Numbers, a CMYK policy only, leaves the defaults.
#[test]
fn color_management_policies_are_checked_and_kept() {
    if !in_own_process("color_settings::color_management_policies_are_checked_and_kept") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policies-kept");
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    let file = dir.join("Color Settings.json");
    let mut s = session();
    s.attach_color_settings(file.clone());
    for bad in [json!({"rgbPolicy": "preserveNumbers"}), json!({"cmykPolicy": "keep"}), json!({"rgbPolicy": 1})] {
        assert!(s.execute("edit.colorSettings", &bad).is_err(), "{bad}");
    }
    assert!(!file.exists(), "a refused change keeps nothing");
    let r = exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert", "cmykPolicy": "preserveNumbers"}));
    assert_eq!((r["rgbPolicy"].as_str(), r["cmykPolicy"].as_str()), (Some("convert"), Some("preserveNumbers")));
    let saved: cms::ColorSettings = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!((saved.rgb_policy, saved.cmyk_policy), (cms::Policy::Convert, cms::Policy::PreserveNumbers));
    cms::set_active(&cms::ColorSettings::default()).unwrap();
    std::fs::write(
        &file,
        json!({"rgb": cms::SRGB, "cmyk": cms::GENERIC_CMYK, "intent": "relative", "bpc": true, "rgbPolicy": "preserveNumbers"}).to_string(),
    )
    .unwrap();
    let mut next = Session::new();
    next.attach_color_settings(file);
    assert_eq!(cms::active_settings(), cms::ColorSettings::default());
}

/// `color.parse` takes `oklch()` only while the working RGB space is sRGB; a hex color still gives
/// its numbers as the document's RGB numbers in another working space.
#[test]
fn color_parse_takes_oklch_only_in_an_srgb_working_space() {
    if !in_own_process("color_settings::color_parse_takes_oklch_only_in_an_srgb_working_space") {
        return;
    }
    let _g = settings();
    let old = cms::active_settings();
    let mut s = session();
    s.execute("edit.colorSettings", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
    let oklch = s.execute("color.parse", &json!({"text": "oklch(0.6 0.1 30)"})).map_err(|e| e.to_string());
    let hex = s.execute("color.parse", &json!({"text": "#33669980"})).map_err(|e| e.to_string());
    cms::set_active(&old).unwrap();
    assert!(oklch.as_ref().unwrap_err().ends_with("OKLCH needs sRGB as the working RGB space"), "{oklch:?}");
    let hex = hex.unwrap();
    assert_eq!((&hex["hex"], &hex["opacity"]), (&json!("#336699"), &json!(50.2)));
    assert!(s.execute("color.parse", &json!({"text": "oklch(0.6 0.1 30)"})).is_ok(), "sRGB again");
}

/// `color.format` writes `oklch()` only while the working RGB space is sRGB, and writes every CSS
/// form of a CMYK color from the RGB numbers the rendering intent gives, so `color.parse` reads each
/// back to the hex color `color.format` gives.
#[test]
fn color_format_writes_every_css_form_through_the_intent() {
    if !in_own_process("color_settings::color_format_writes_every_css_form_through_the_intent") {
        return;
    }
    let _g = settings();
    let old = cms::active_settings();
    let mut s = session();
    let format = |s: &mut Session, color: &serde_json::Value, notation: &str| {
        s.execute("color.format", &json!({"color": color, "notation": notation})).map(|r| r["text"].as_str().unwrap_or_default().to_string())
    };
    s.execute("edit.colorSettings", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
    let wide = format(&mut s, &json!("#336699"), "oklch").map_err(|e| e.to_string());
    // The Generic CMYK profile's file loaded as an ICC profile, which converts through the intent.
    let icc = cms::register_icc(&cms::icc_bytes(cms::GENERIC_CMYK).unwrap(), Some("Format Intent CMYK".into())).unwrap().name;
    s.execute("edit.colorSettings", &json!({"rgb": cms::SRGB, "cmyk": icc, "intent": "absolute"})).unwrap();
    let cyan = json!({"c": 100, "m": 0, "y": 0, "k": 0});
    let absolute = cms::active().cmyk_to_rgb([1.0, 0.0, 0.0, 0.0], cms::Intent::AbsoluteColorimetric).map(|v| (v * 255.0).round() as u8);
    let intents_differ =
        absolute != cms::active().cmyk_to_rgb([1.0, 0.0, 0.0, 0.0], cms::Intent::RelativeColorimetric).map(|v| (v * 255.0).round() as u8);
    // Collected as results, so that a failure still restores the process-wide settings first.
    let mut read_back = vec![];
    for notation in ["hex", "rgb", "hsl", "oklch"] {
        let text = format(&mut s, &cyan, notation).map_err(|e| e.to_string());
        let hex = text.clone().and_then(|t| s.execute("color.parse", &json!({"text": t})).map(|r| r["hex"].clone()).map_err(|e| e.to_string()));
        read_back.push((notation, text, hex));
    }
    cms::set_active(&old).unwrap();
    cms::unregister_icc(&icc);
    assert!(wide.as_ref().unwrap_err().ends_with("OKLCH needs sRGB as the working RGB space"), "{wide:?}");
    assert!(intents_differ, "absolute and relative colorimetric give cyan the same RGB");
    let hex = read_back[0].1.clone().unwrap();
    let [r, g, b] = absolute;
    assert_eq!(hex, format!("#{r:02x}{g:02x}{b:02x}"), "hex is the absolute colorimetric RGB");
    for (notation, text, back) in read_back {
        assert_eq!(back, Ok(json!(hex)), "{notation}: {text:?}");
    }
}

/// The Ask boxes of Edit › Color Settings are checked, come back in the reply and are kept in
/// `Color Settings.json`.
#[test]
fn ask_boxes_are_checked_and_kept() {
    if !in_own_process("color_settings::ask_boxes_are_checked_and_kept") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("ask-kept");
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    let file = dir.join("Color Settings.json");
    let mut s = session();
    s.attach_color_settings(file.clone());
    let r = exec(&mut s, "edit.colorSettings", json!({}));
    assert_eq!(
        (r["askMismatchOpen"].as_bool(), r["askMismatchPaste"].as_bool(), r["askMissingOpen"].as_bool()),
        (Some(false), Some(false), Some(false))
    );
    for bad in [json!({"askMismatchOpen": "yes"}), json!({"askMismatchPaste": 1}), json!({"askMissingOpen": []})] {
        assert!(s.execute("edit.colorSettings", &bad).is_err(), "{bad}");
    }
    assert!(!file.exists(), "a refused change keeps nothing");
    let r = exec(&mut s, "edit.colorSettings", json!({"askMismatchOpen": true, "askMissingOpen": true}));
    assert_eq!(
        (r["askMismatchOpen"].as_bool(), r["askMismatchPaste"].as_bool(), r["askMissingOpen"].as_bool()),
        (Some(true), Some(false), Some(true))
    );
    let saved: cms::ColorSettings = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(saved.ask_mismatch_open && !saved.ask_mismatch_paste && saved.ask_missing_open);
}

/// Two saved documents with a blue rectangle (`blue`, filled `blue0`): `tagged`, assigned Wide
/// Gamut RGB, and `plain`, untagged. The files go when it drops, and the Color Settings go back to
/// the defaults.
struct ProfileFiles {
    _reset: ColorSettingsReset,
    _dir: vectorcraft_testkit::TempDir,
    tagged: std::path::PathBuf,
    plain: std::path::PathBuf,
    blue: vectorcraft_doc::NodeId,
    blue0: vectorcraft_color::Color,
}

#[allow(clippy::unwrap_used, reason = "a test helper: a file that can't be written fails the test")]
fn profile_files(tag: &str) -> ProfileFiles {
    let dir = fresh_dir(tag);
    let reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    std::fs::create_dir_all(&dir).unwrap();
    let (tagged, plain) = (dir.join("tagged.vectorcraft"), dir.join("plain.vectorcraft"));
    let mut s = session();
    let blue = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [blue.0], "color": "#3366cc"}));
    exec(&mut s, "file.saveAs", json!({"path": plain.to_str().unwrap()}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    exec(&mut s, "file.saveAs", json!({"path": tagged.to_str().unwrap()}));
    let blue0 = fill_of(&s, blue);
    ProfileFiles { _reset: reset, _dir: dir, tagged, plain, blue, blue0 }
}

/// The fill color of object `id` in the active document.
#[allow(clippy::unwrap_used, reason = "a test helper: a missing object or fill fails the test")]
fn fill_of(s: &Session, id: vectorcraft_doc::NodeId) -> vectorcraft_color::Color {
    s.doc().unwrap().doc.node(id).and_then(|n| n.appearance.fill()).and_then(|f| f.paint.color()).unwrap()
}

/// `document.open` of `path` with the params `extra` in a new session → the reply, and the session.
#[allow(clippy::unwrap_used, reason = "a test helper: params that are not an object fail the test")]
fn open_with(path: &std::path::Path, extra: serde_json::Value) -> (Result<serde_json::Value, String>, Session) {
    let mut s = session();
    let mut p = json!({"path": path.to_str().unwrap()});
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    let r = s.execute("document.open", &p).map_err(|e| e.to_string());
    (r, s)
}

/// `document.open`'s `profileChoice` answers what Color Settings' Profile Mismatches box asks: for
/// a document tagged with another profile than the working space of its color mode it keeps the
/// profile, converts the colors or discards the profile in place of the policy. A missing choice
/// for it is not used.
#[test]
fn profile_choice_answers_a_mismatch() {
    if !in_own_process("color_settings::profile_choice_answers_a_mismatch") {
        return;
    }
    let _g = settings();
    let ProfileFiles { tagged, blue, blue0, .. } = &profile_files("profile-mismatch");
    let (tagged, blue, blue0) = (tagged.as_path(), *blue, *blue0);
    let fill = |s: &Session| fill_of(s, blue);
    let open = open_with;
    let mut s = session();

    // Each choice in place of the policy (Preserve Embedded Profiles).
    let (r, kept) = open(tagged, json!({"profileChoice": "useEmbedded"}));
    let r = r.unwrap();
    assert_eq!(r["profileChoice"], json!({"issue": "mismatch", "model": "rgb", "choice": "useEmbedded"}));
    assert_eq!((doc_profiles(&kept.doc().unwrap().doc).0, fill(&kept)), (Some(cms::WIDE_GAMUT_RGB.into()), blue0));
    let (r, discarded) = open(tagged, json!({"profileChoice": "discard"}));
    let r = r.unwrap();
    assert_eq!((doc_profiles(&discarded.doc().unwrap().doc).0, fill(&discarded)), (None, blue0), "the numbers stay");
    assert!(discarded.doc().unwrap().is_dirty());
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("as chosen when it was opened")), "{r}");
    let (r, converted) = open(tagged, json!({"profileChoice": "convert"}));
    assert_eq!(r.unwrap()["profileChoice"]["choice"], "convert");
    let source = cms::for_document(Some(cms::WIDE_GAMUT_RGB), None);
    let blue1 = fill(&converted);
    assert_eq!(doc_profiles(&converted.doc().unwrap().doc).0, None);
    assert!(blue1 != blue0 && cms::delta_e2000(source.lab(&blue0), cms::working().lab(&blue1)) < 1.0, "{blue0:?} → {blue1:?}");
    // Under policy Off, Use Embedded keeps the profile.
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "off"}));
    let (_, kept) = open(tagged, json!({"profileChoice": "useEmbedded"}));
    assert_eq!(doc_profiles(&kept.doc().unwrap().doc).0, Some(cms::WIDE_GAMUT_RGB.into()));
    // A missing choice for a mismatched document is not used: the policy applies.
    let (r, off) = open(tagged, json!({"profileChoice": "leave"}));
    assert!(r.unwrap().get("profileChoice").is_none());
    assert_eq!(doc_profiles(&off.doc().unwrap().doc).0, None);
}

/// `document.open`'s `profileChoice` answers what the Missing Profiles box asks: an untagged
/// document is left, assigned the working space or assigned a profile, its numbers kept. A
/// mismatch choice for it is not used, and wrong choices are refused.
#[test]
fn profile_choice_answers_a_missing_profile() {
    if !in_own_process("color_settings::profile_choice_answers_a_missing_profile") {
        return;
    }
    let _g = settings();
    let ProfileFiles { tagged, plain, blue, blue0, .. } = &profile_files("profile-missing");
    let (tagged, plain, blue, blue0) = (tagged.as_path(), plain.as_path(), *blue, *blue0);
    let fill = |s: &Session| fill_of(s, blue);
    let open = open_with;
    let (r, left) = open(plain, json!({"profileChoice": "leave"}));
    assert_eq!(r.unwrap()["profileChoice"], json!({"issue": "missing", "model": "rgb", "choice": "leave"}));
    assert_eq!(doc_profiles(&left.doc().unwrap().doc).0, None);
    assert!(!left.doc().unwrap().is_dirty());
    let (_, working) = open(plain, json!({"profileChoice": "assignWorking"}));
    assert_eq!(doc_profiles(&working.doc().unwrap().doc).0.as_deref(), Some(cms::canonical_name(cms::SRGB)));
    assert!(working.doc().unwrap().is_dirty());
    let (_, p3) = open(plain, json!({"profileChoice": "assign", "assignProfile": cms::DISPLAY_P3}));
    assert_eq!((doc_profiles(&p3.doc().unwrap().doc).0, fill(&p3)), (Some(cms::DISPLAY_P3.into()), blue0), "assigning keeps the numbers");
    // A mismatch choice for an untagged document is not used.
    let (r, plain_kept) = open(plain, json!({"profileChoice": "convert"}));
    assert!(r.unwrap().get("profileChoice").is_none());
    assert_eq!(doc_profiles(&plain_kept.doc().unwrap().doc).0, None);

    for bad in [
        json!({"profileChoice": "bogus"}),
        json!({"profileChoice": "assign"}),
        json!({"profileChoice": "discard", "assignProfile": cms::DISPLAY_P3}),
        json!({"assignProfile": cms::DISPLAY_P3}),
        json!({"profileChoice": 3}),
    ] {
        assert!(open(tagged, bad.clone()).0.is_err(), "{bad}");
    }
    let (r, none) = open(plain, json!({"profileChoice": "assign", "assignProfile": cms::DEVICE_CMYK}));
    assert!(r.unwrap_err().contains("unknown rgb profile"), "a CMYK profile can't tag an RGB document");
    assert_eq!(none.documents().len(), 1, "nothing opened");
}

/// The app's half of the open prompts: a file read with asking stops at the question when its box
/// is on (never without asking), and opens as answered, or as the policy says when it opens
/// unanswered. A refused answer leaves it waiting.
#[test]
fn a_read_waits_for_the_profile_answer() {
    if !in_own_process("color_settings::a_read_waits_for_the_profile_answer") {
        return;
    }
    let _g = settings();
    let ProfileFiles { tagged, plain, blue, blue0, .. } = &profile_files("profile-wait");
    let (blue, blue0) = (*blue, *blue0);
    let fill = |s: &Session| fill_of(s, blue);
    let mut s = session();
    let source = cms::for_document(Some(cms::WIDE_GAMUT_RGB), None);
    let blue1 = source.convert_into(&cms::working(), &blue0, cms::working().settings().intent);
    let bytes = std::fs::read(tagged).unwrap();
    let name = tagged.to_str().unwrap();
    let read =
        |ask: bool| vectorcraft_engine::cmd::fileio::read_for_open_asking(name, &bytes, Some(name.into()), &json!({}), false, false, ask).unwrap();
    assert!(read(true).question().is_none(), "the box is off");
    exec(&mut s, "edit.colorSettings", json!({"askMismatchOpen": true, "rgbPolicy": "convert"}));
    assert!(read(false).question().is_none(), "document.open never asks");
    let mut waiting = read(true);
    let q = waiting.question().unwrap();
    assert_eq!((q.issue, q.profile.as_deref(), q.default.id()), (ProfileIssue::Mismatch, Some(cms::WIDE_GAMUT_RGB), "convert"));
    assert_eq!(waiting.name(), "tagged.vectorcraft");
    waiting.answer(ProfileChoice::Discard).unwrap();
    assert!(waiting.question().is_none(), "answered");
    let mut opened = session();
    let r = vectorcraft_engine::cmd::fileio::open_read(&mut opened, waiting).unwrap();
    assert_eq!(r["profileChoice"]["choice"], "discard");
    assert_eq!((doc_profiles(&opened.doc().unwrap().doc).0, fill(&opened)), (None, blue0));
    // Unanswered, it opens as the policy (Convert to Working Space) says.
    let mut opened = session();
    vectorcraft_engine::cmd::fileio::open_read(&mut opened, read(true)).unwrap();
    assert_eq!((doc_profiles(&opened.doc().unwrap().doc).0, fill(&opened)), (None, blue1));
    // A missing answer to a mismatch is not used: the policy decides.
    let mut waiting = read(true);
    waiting.answer(ProfileChoice::Leave).unwrap();
    let mut opened = session();
    let r = vectorcraft_engine::cmd::fileio::open_read(&mut opened, waiting).unwrap();
    assert!(r.get("profileChoice").is_none());
    assert_eq!(fill(&opened), blue1);
    // Missing Profiles: Ask When Opening, starting on assigning the working space under Convert.
    exec(&mut s, "edit.colorSettings", json!({"askMismatchOpen": false, "askMissingOpen": true}));
    assert!(read(true).question().is_none(), "the mismatch box is off now");
    let plain_bytes = std::fs::read(plain).unwrap();
    let mut waiting =
        vectorcraft_engine::cmd::fileio::read_for_open_asking("plain.vectorcraft", &plain_bytes, None, &json!({}), false, false, true).unwrap();
    let q = waiting.question().unwrap();
    assert_eq!((q.issue, q.profile.as_deref(), q.default.id()), (ProfileIssue::Missing, None, "assignWorking"));
    assert!(waiting.answer(ProfileChoice::Assign(cms::DEVICE_CMYK.into())).is_err(), "not an RGB profile");
    assert!(waiting.question().is_some(), "still waiting after a refused answer");
    waiting.answer(ProfileChoice::Assign(cms::DISPLAY_P3.into())).unwrap();
    let mut opened = session();
    vectorcraft_engine::cmd::fileio::open_read(&mut opened, waiting).unwrap();
    assert_eq!(doc_profiles(&opened.doc().unwrap().doc).0, Some(cms::DISPLAY_P3.into()));
}

/// A document tagged with a profile, read to open or to make a new document from, opens as the
/// policies and working spaces in force when it opens say, with their notes alone. The work of
/// Color Settings changed since it was read is left to do again, and a canceled one still is. A
/// document whose question was answered stays as chosen, and one that has a question only since the
/// change is asked about first.
#[test]
fn a_read_document_follows_policies_changed_before_it_opens() {
    if !in_own_process("color_settings::a_read_document_follows_policies_changed_before_it_opens") {
        return;
    }
    use vectorcraft_engine::cancel::{CancelToken, scope};
    use vectorcraft_engine::cmd::fileio::{TemplatePrefs, open_read, open_template, read_for_open_asking, read_for_template};
    let _g = settings();
    let ProfileFiles { tagged, blue, .. } = &profile_files("profile-reread");
    let bytes = std::fs::read(tagged).unwrap();
    let name = tagged.to_str().unwrap();
    for template in [false, true] {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded", "cmykPolicy": "preserveEmbedded"}));
        let mut read = if template {
            read_for_template(name, &bytes, Some(name), &TemplatePrefs::default()).unwrap()
        } else {
            read_for_open_asking(name, &bytes, Some(name.into()), &json!({}), false, false, true).unwrap()
        };
        exec(&mut s, "edit.colorSettings", json!({"rgb": cms::DISPLAY_P3}));
        assert!(!read.read_left(), "template: {template}: a kept profile does not depend on the working space");
        for change in [json!({"rgbPolicy": "convert"}), json!({"rgb": cms::SRGB})] {
            exec(&mut s, "edit.colorSettings", change.clone());
            assert!(read.read_left(), "template: {template}, {change}");
            let token = CancelToken::new();
            token.cancel();
            assert!(scope(&token, None, || read.finish_read()).is_err());
            assert!(read.read_left(), "template: {template}, {change}: canceled, so left to do");
            read.finish_read().unwrap();
            assert!(!read.read_left(), "template: {template}, {change}: done");
        }
        let opened = open_read(&mut s, read).unwrap();
        let mut at_once = session();
        let want = if template {
            open_template(&mut at_once, name, &bytes, Some(name)).unwrap()
        } else {
            exec(&mut at_once, "document.open", json!({"path": name}))
        };
        assert_eq!(opened["warnings"], want["warnings"], "template: {template}");
        assert_eq!(opened["warnings"].as_array().unwrap().len(), 1, "{opened}");
        assert_eq!(doc_profiles(&s.doc().unwrap().doc).0, None, "template: {template}: converted");
        assert_eq!(fill_of(&s, *blue), fill_of(&at_once, *blue), "template: {template}: from the file's colors");
        assert!(s.doc().unwrap().is_dirty());
    }

    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"askMismatchOpen": true}));
    let mut waiting = read_for_open_asking(name, &bytes, Some(name.into()), &json!({}), false, false, true).unwrap();
    waiting.answer(ProfileChoice::UseEmbedded).unwrap();
    waiting.finish_read().unwrap();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "off"}));
    assert!(!waiting.read_left(), "the answer stands");
    open_read(&mut s, waiting).unwrap();
    assert_eq!(doc_profiles(&s.doc().unwrap().doc).0.as_deref(), Some(cms::WIDE_GAMUT_RGB));

    // Read without a question, in the file's own working space: another one asks before the policy
    // converts anything, and the answer is followed. A template asks nothing.
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::WIDE_GAMUT_RGB, "rgbPolicy": "convert"}));
    let mut asked = read_for_open_asking(name, &bytes, Some(name.into()), &json!({}), false, false, true).unwrap();
    let mut template = read_for_template(name, &bytes, Some(name), &TemplatePrefs::default()).unwrap();
    assert!(asked.ask().is_none() && !asked.read_left(), "read through");
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB}));
    assert_eq!(asked.ask().unwrap().working, cms::canonical_name(cms::SRGB));
    asked.answer(ProfileChoice::UseEmbedded).unwrap();
    asked.finish_read().unwrap();
    open_read(&mut s, asked).unwrap();
    assert_eq!(doc_profiles(&s.doc().unwrap().doc).0.as_deref(), Some(cms::WIDE_GAMUT_RGB));
    assert!(template.ask().is_none() && template.read_left());
    open_read(&mut s, template).unwrap();
    assert_eq!(doc_profiles(&s.doc().unwrap().doc).0, None, "converted");
}

/// Of two linked files, only the RGB one is gone when they are read again in other CMYK settings: it keeps
/// its image, and no note is given, because the inks of the other one go through the settings now.
#[test]
fn a_kept_image_without_inks_gives_no_note_about_the_inks_of_another_linked_file() {
    if !in_own_process("color_settings::a_kept_image_without_inks_gives_no_note_about_the_inks_of_another_linked_file") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let dir = fresh_dir("policy-other-link-gone");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (plain, inks, document) = (dir.join("plain.png"), dir.join("inks.tif"), dir.join("both.vectorcraft"));
    let document = document.to_str().unwrap();
    let png = tagged_png(&image::RgbImage::from_pixel(300, 20, image::Rgb([200, 30, 30])).into(), &cms::icc_bytes(cms::SRGB).unwrap());
    std::fs::write(&plain, png).unwrap();
    std::fs::write(&inks, see_through_cmyk_tiff(300, 20)).unwrap();
    let mut s = session();
    exec(
        &mut s,
        "edit.colorSettings",
        json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded", "cmykPolicy": "preserveEmbedded", "cmyk": cms::GENERIC_CMYK}),
    );
    for path in [&plain, &inks] {
        exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    }
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    exec(&mut s, "file.saveAs", json!({"path": document}));
    let bytes = std::fs::read(document).unwrap();
    let mut s = session();
    let mut read = read_for_open_asking(document, &bytes, Some(document.into()), &json!({}), false, false, true).unwrap();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert", "cmyk": cms::DEVICE_CMYK}));
    std::fs::remove_file(&plain).unwrap();
    read.finish_read().unwrap();
    let r = open_read(&mut s, read).unwrap();
    let doc = &s.doc().unwrap().doc;
    let shown: Vec<bool> = image_nodes(&s)
        .iter()
        .filter_map(|n| match &n.kind {
            vectorcraft_doc::NodeKind::Image(im) => Some(!doc.images[&im.key].is_proxy()),
            _ => None,
        })
        .collect();
    assert_eq!(shown, [true, true], "{r}");
    assert_eq!(r["missingLinks"].as_array().map_or(0, Vec::len), 0, "{r}");
    let notes = r["warnings"].as_array().map_or(0, |w| w.iter().filter(|w| *w == OLD_INK_COLORS).count());
    assert_eq!(notes, 0, "{r}");
}

/// The linked file of a document tagged with a profile is read again when other policies apply to the
/// document before it opens. When the file is gone by then, the image keeps the pixels read first, with a
/// note only when its inks would take other colors now. A modified file keeps the first pixels and is
/// reported as modified with Update Links set to Manually. A file missing from the start keeps its preview.
#[test]
fn a_document_that_follows_changed_policies_keeps_a_linked_image_that_is_gone() {
    if !in_own_process("color_settings::a_document_that_follows_changed_policies_keeps_a_linked_image_that_is_gone") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let dir = fresh_dir("policy-link-gone");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let png = tagged_png(&image::RgbImage::from_pixel(300, 20, image::Rgb([200, 30, 30])).into(), &cms::icc_bytes(cms::SRGB).unwrap());
    let policies = json!({"rgbPolicy": "convert"});
    let inks = json!({"rgbPolicy": "convert", "cmyk": cms::DEVICE_CMYK});
    // A saved preview is smaller than 300 pixels.
    for (name, file, change, notes) in [("plain.png", &png, &policies, 0), ("inks.tif", &see_through_cmyk_tiff(300, 20), &inks, 1)] {
        let (path, document) = (dir.join(name), dir.join(format!("{name}.vectorcraft")));
        let document = document.to_str().unwrap();
        std::fs::write(&path, file).unwrap();
        let start = json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded", "cmykPolicy": "preserveEmbedded", "cmyk": cms::GENERIC_CMYK});
        let mut s = session();
        exec(&mut s, "edit.colorSettings", start.clone());
        exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
        exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
        exec(&mut s, "file.saveAs", json!({"path": document}));
        let bytes = std::fs::read(document).unwrap();
        let cases = [(true, true, false), (true, false, false), (false, false, false)];
        let modified_case = (name == "plain.png").then_some((true, true, true));
        for (first, second, modified) in cases.into_iter().chain(modified_case) {
            let case = format!("{name}, first: {first}, second: {second}, modified: {modified}");
            let set = |there: bool| if there { std::fs::write(&path, file) } else { std::fs::remove_file(&path).or(Ok(())) };
            let mut s = session();
            exec(&mut s, "edit.colorSettings", start.clone());
            set(first).unwrap();
            let mut at_first = session();
            at_first.prefs.update_links = "manually".into();
            exec(&mut at_first, "document.open", json!({"path": document}));
            let was = only_image(&at_first).0;
            assert_eq!(was.is_proxy(), !first, "{case}");
            let update = at_first.prefs.update_links == "automatically";
            let mut read = read_for_open_asking(document, &bytes, Some(document.into()), &json!({}), update, false, true).unwrap();
            exec(&mut s, "edit.colorSettings", change.clone());
            assert!(read.read_left(), "{case}");
            if modified {
                let changed =
                    tagged_png(&image::RgbImage::from_pixel(400, 20, image::Rgb([30, 30, 200])).into(), &cms::icc_bytes(cms::SRGB).unwrap());
                std::fs::write(&path, changed).unwrap();
            } else {
                set(second).unwrap();
            }
            read.finish_read().unwrap();
            assert!(!read.read_left(), "{case}: done");
            let r = open_read(&mut s, read).unwrap();
            assert_eq!(doc_profiles(&s.doc().unwrap().doc).0, None, "{case}: converted");
            let now = only_image(&s).0;
            assert_eq!(now.is_proxy(), !first, "{case}");
            if !second || modified {
                assert!(now.bytes == was.bytes, "{case}: other pixels");
            }
            if modified {
                assert_eq!(r["modifiedLinks"].as_array().unwrap().len(), 1, "{case}: {r}");
                assert_eq!(r["modifiedLinks"][0]["name"], name, "{case}: {r}");
            }
            let missing = r["missingLinks"].as_array().map_or(0, Vec::len);
            assert_eq!(missing, usize::from(!first), "{case}: {r}");
            let count = |note: &str| r["warnings"].as_array().map_or(0, |w| w.iter().filter(|w| *w == note).count());
            let kept = first && !second;
            assert_eq!(count(OLD_INK_COLORS), if kept { notes } else { 0 }, "{case}: {r}");
            assert_eq!(count(KEPT_LINKS), usize::from(kept), "{case}: {r}");
        }
    }
}

/// A linked CMYK image that is gone when its document is read again keeps its inks and its choice of
/// profile. Its preview is made again in the colors the inks have now, so no note says that they have
/// other ones: with the working CMYK profile changed, an image without a profile shows through the new
/// one, and one that shows its inks through its own profile looks as before.
#[test]
fn a_kept_linked_cmyk_image_has_a_preview_in_the_new_colors() {
    if !in_own_process("color_settings::a_kept_linked_cmyk_image_has_a_preview_in_the_new_colors") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let dir = fresh_dir("policy-cmyk-link-gone");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let magenta = [0.0, 1.0, 0.0, 0.0];
    let rgb8 = |c: [f32; 3]| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
    for (name, profile) in [("untagged.tif", None), ("tagged.tif", Some(&icc[..]))] {
        let (path, document) = (dir.join(name), dir.join(format!("{name}.vectorcraft")));
        let document = document.to_str().unwrap();
        // A preview is at most 256 pixels wide.
        std::fs::write(&path, cmyk_tiff(300, [0, 255, 0, 0], profile)).unwrap();
        let mut s = session();
        exec(
            &mut s,
            "edit.colorSettings",
            json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded", "cmykPolicy": "preserveEmbedded", "cmyk": cms::GENERIC_CMYK}),
        );
        exec(&mut s, "file.place", json!({"path": path.to_str().unwrap(), "link": true}));
        assert_eq!(shown_through_own(&s), [profile.is_some()], "{name}");
        exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
        exec(&mut s, "file.saveAs", json!({"path": document}));
        let bytes = std::fs::read(document).unwrap();
        let mut s = session();
        let mut read = read_for_open_asking(document, &bytes, Some(document.into()), &json!({}), false, false, true).unwrap();
        let shown = || match profile {
            Some(icc) => rgb8(cms::working().with_cmyk_icc(icc).unwrap().cmyk_to_srgb(magenta, false)),
            None => rgb8(cms::working().cmyk_to_srgb(magenta, false)),
        };
        let first = shown();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert", "cmyk": cms::DEVICE_CMYK}));
        let want = shown();
        assert_eq!(near_rgb(first, want), profile.is_some(), "{name}: {first:?} and {want:?}");
        std::fs::remove_file(&path).unwrap();
        read.finish_read().unwrap();
        let r = open_read(&mut s, read).unwrap();

        let nodes = image_nodes(&s);
        let vectorcraft_doc::NodeKind::Image(im) = &nodes[0].kind else { panic!("an image") };
        let blob = s.doc().unwrap().doc.images[&im.key].clone();
        assert!(!blob.is_proxy() && blob.is_cmyk(), "{name}: {r}");
        assert_eq!(shown_through_own(&s), [profile.is_some()], "{name}");
        let preview = image::load_from_memory(&blob.proxy.expect("a preview")).unwrap().to_rgb8();
        assert_eq!(preview.dimensions(), (256, 256), "{name}");
        let got = preview.get_pixel(128, 128).0.map(i32::from);
        assert!(near_rgb(got, want), "{name}: {got:?}, not {want:?}");
        let warnings = r["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w == KEPT_LINKS), "{name}: {r}");
        assert!(!warnings.iter().any(|w| w == OLD_INK_COLORS), "{name}: {r}");
    }
}

/// An image updated on open from a file whose CMYK profile can't be used keeps the note that says so,
/// once, when the file is gone at the second read.
#[test]
fn a_kept_updated_image_keeps_the_note_about_its_profile() {
    if !in_own_process("color_settings::a_kept_updated_image_keeps_the_note_about_its_profile") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let dir = fresh_dir("policy-updated-link-note");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (path, document) = (dir.join("magenta.tif"), dir.join("linked.vectorcraft"));
    let document = document.to_str().unwrap();
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    std::fs::write(&path, cmyk_tiff(300, [0, 255, 0, 0], Some(&icc))).unwrap();
    let mut s = session();
    exec(
        &mut s,
        "edit.colorSettings",
        json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded", "cmykPolicy": "preserveEmbedded", "cmyk": cms::GENERIC_CMYK}),
    );
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap(), "link": true}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    exec(&mut s, "file.saveAs", json!({"path": document}));
    std::fs::write(&path, cmyk_tiff(320, [0, 255, 0, 0], Some(&broken_cmyk_icc()))).unwrap();
    let bytes = std::fs::read(document).unwrap();
    let mut read = read_for_open_asking(document, &bytes, Some(document.into()), &json!({}), true, false, true).unwrap();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    std::fs::remove_file(&path).unwrap();
    read.finish_read().unwrap();
    let r = open_read(&mut s, read).unwrap();
    assert_eq!(r["updatedLinks"][0]["name"], "magenta.tif", "{r}");
    let nodes = image_nodes(&s);
    let vectorcraft_doc::NodeKind::Image(im) = &nodes[0].kind else { panic!("an image") };
    assert_eq!((im.width, im.height), (320, 320), "{r}");
    let notes = r["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str());
    let notes = notes.filter(|w| w.starts_with("magenta.tif: the CMYK profile the image embeds can't be used")).count();
    assert_eq!(notes, 1, "{r}");
}

/// A policy reread keeps the first read and its profile warning when a different file is found beside the document.
#[test]
fn a_policy_reread_reports_only_the_first_update_for_a_missing_file() {
    if !in_own_process("color_settings::a_policy_reread_reports_only_the_first_update_for_a_missing_file") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("policy-substitute-link-note");
    let assets = dir.join("assets");
    std::fs::create_dir(&assets).unwrap();
    let path = assets.join("magenta.tif");
    let saved = dir.join("linked.vectorcraft");
    let saved = saved.to_str().unwrap();
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let broken = broken_cmyk_icc();
    std::fs::write(dir.join("magenta.tif"), cmyk_tiff(340, [0, 255, 0, 0], Some(&broken))).unwrap();

    for (update, first_warns) in [(true, false), (true, true), (false, false)] {
        std::fs::write(&path, cmyk_tiff(300, [0, 255, 0, 0], Some(&icc))).unwrap();
        let mut s = session();
        exec(
            &mut s,
            "edit.colorSettings",
            json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded", "cmykPolicy": "preserveEmbedded", "cmyk": cms::GENERIC_CMYK}),
        );
        exec(&mut s, "file.place", json!({"path": path, "link": true}));
        exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
        exec(&mut s, "file.saveAs", json!({"path": saved}));
        if update {
            let updated_icc = if first_warns { &broken[..] } else { &icc[..] };
            std::fs::write(&path, cmyk_tiff(320, [0, 255, 0, 0], Some(updated_icc))).unwrap();
        }
        let bytes = std::fs::read(saved).unwrap();
        let mut read = read_for_open_asking(saved, &bytes, Some(saved.into()), &json!({}), update, false, true).unwrap();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
        std::fs::remove_file(&path).unwrap();
        read.finish_read().unwrap();
        let r = open_read(&mut s, read).unwrap();
        assert_eq!(only_image(&s).1.width(), if update { 320 } else { 300 }, "{r}");
        assert_eq!(r["missingLinks"], json!([]), "{r}");
        assert_eq!(r["modifiedLinks"], json!([]), "{r}");
        assert_eq!(r["updatedLinks"].as_array().unwrap().len(), usize::from(update), "{r}");
        if update {
            assert_eq!(r["updatedLinks"][0]["name"], "magenta.tif", "{r}");
        }
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().filter(|w| *w == KEPT_LINKS).count(), 1, "{r}");
        let profile = warnings.iter().filter_map(|w| w.as_str()).filter(|w| w.contains(UNUSABLE_CMYK_PROFILE));
        assert_eq!(profile.count(), usize::from(first_warns), "{r}");
    }
}

/// A linked document that is gone when the document that shows it is read again under a new color policy
/// is reported as an image is: not as missing when the first read found it, and as missing when it was
/// gone from the start.
#[test]
fn a_kept_placed_document_is_missing_only_when_it_was_from_the_start() {
    if !in_own_process("color_settings::a_kept_placed_document_is_missing_only_when_it_was_from_the_start") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let dir = fresh_dir("policy-placed-document-missing");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (part, document) = (dir.join("part.vectorcraft"), dir.join("whole.vectorcraft"));
    let (part, document) = (part.to_str().unwrap(), document.to_str().unwrap());
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    exec(&mut s, "file.saveAs", json!({"path": part}));
    let start = json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded"});
    let mut s = session();
    exec(&mut s, "edit.colorSettings", start.clone());
    exec(&mut s, "file.place", json!({"path": part, "link": true}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    exec(&mut s, "file.saveAs", json!({"path": document}));
    let bytes = std::fs::read(document).unwrap();
    // The first pass removes the file after the first read, so it is gone from the start in the second.
    for gone_from_start in [false, true] {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", start.clone());
        let mut read = read_for_open_asking(document, &bytes, Some(document.into()), &json!({}), false, false, true).unwrap();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
        if !gone_from_start {
            std::fs::remove_file(part).unwrap();
        }
        read.finish_read().unwrap();
        let r = open_read(&mut s, read).unwrap();
        assert_eq!(r["missingLinks"].as_array().unwrap().len(), usize::from(gone_from_start), "gone from the start: {gone_from_start}: {r}");
        let kept = r["warnings"].as_array().map_or(0, |w| w.iter().filter(|w| *w == KEPT_LINKS).count());
        assert_eq!(kept, usize::from(!gone_from_start), "gone from the start: {gone_from_start}: {r}");
    }
}

/// A linked image found beside the moved document keeps that link when the second read cannot find it.
#[test]
fn a_kept_linked_image_points_to_where_the_first_read_finds_it() {
    if !in_own_process("color_settings::a_kept_linked_image_points_to_where_the_first_read_finds_it") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let dir = fresh_dir("policy-link-moved");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (path, document) = (dir.join("image.png"), dir.join("linked.vectorcraft"));
    let png = tagged_png(&image::RgbImage::from_pixel(300, 20, image::Rgb([200, 30, 30])).into(), &cms::icc_bytes(cms::SRGB).unwrap());
    std::fs::write(&path, png).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded"}));
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    exec(&mut s, "file.saveAs", json!({"path": document.to_str().unwrap()}));

    let moved = dir.join("moved");
    std::fs::create_dir(&moved).unwrap();
    let (moved_path, moved_document) = (moved.join("image.png"), moved.join("linked.vectorcraft"));
    std::fs::rename(&path, &moved_path).unwrap();
    std::fs::rename(&document, &moved_document).unwrap();
    let document = moved_document.to_str().unwrap();
    let bytes = std::fs::read(document).unwrap();
    let mut s = session();
    let mut read = read_for_open_asking(document, &bytes, Some(document.into()), &json!({}), false, false, true).unwrap();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    std::fs::remove_file(&moved_path).unwrap();
    read.finish_read().unwrap();
    open_read(&mut s, read).unwrap();

    assert!(!only_image(&s).0.is_proxy());
    let nodes = image_nodes(&s);
    let vectorcraft_doc::NodeKind::Image(im) = &nodes[0].kind else { panic!("expected an image") };
    assert_eq!(std::path::Path::new(&im.link.as_ref().unwrap().path), moved_path.as_path());
}

/// A linked image updated on open keeps the placement and pixels of the updated file when the
/// document is read again under a new color policy and the file is gone.
#[test]
fn a_kept_linked_image_uses_the_updated_file_dimensions() {
    if !in_own_process("color_settings::a_kept_linked_image_uses_the_updated_file_dimensions") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let dir = fresh_dir("policy-link-file-dimensions");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (path, document) = (dir.join("image.png"), dir.join("linked.vectorcraft"));
    let document = document.to_str().unwrap();
    let icc = cms::icc_bytes(cms::SRGB).unwrap();
    let png = |width| tagged_png(&image::RgbImage::from_pixel(width, 20, image::Rgb([200, 30, 30])).into(), &icc);
    std::fs::write(&path, png(300)).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded"}));
    let placed = exec(&mut s, "file.place", json!({"path": path.to_str().unwrap(), "link": true}));
    exec(&mut s, "links.placementOptions", json!({"ids": placed["ids"], "preserve": "fileDimensions"}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    exec(&mut s, "file.saveAs", json!({"path": document}));
    let bounds = |s: &Session| image_nodes(s)[0].geometric_bounds().unwrap();
    let saved_bounds = bounds(&s);

    std::fs::write(&path, png(400)).unwrap();
    let bytes = std::fs::read(document).unwrap();
    let mut read = read_for_open_asking(document, &bytes, Some(document.into()), &json!({}), true, false, true).unwrap();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    assert!(read.read_left());
    let mut with_file = session();
    with_file.prefs.update_links = "automatically".into();
    exec(&mut with_file, "document.open", json!({"path": document}));
    let updated_bounds = bounds(&with_file);
    let (_, updated, _) = only_image(&with_file);
    assert_ne!(updated_bounds, saved_bounds);
    assert_eq!((updated.width(), updated.height()), (400, 20));

    std::fs::remove_file(&path).unwrap();
    read.finish_read().unwrap();
    let r = open_read(&mut s, read).unwrap();
    assert_eq!(r["updatedLinks"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["updatedLinks"][0]["name"], "image.png", "{r}");
    assert_eq!(r["missingLinks"].as_array().unwrap().len(), 0, "{r}");
    let (_, kept, _) = only_image(&s);
    assert_eq!(bounds(&s), updated_bounds);
    assert_eq!((kept.width(), kept.height()), (updated.width(), updated.height()));
}

/// A linked document updated on open stays as it was updated when the document that shows it is read
/// again under a new color policy and the linked file is gone.
#[test]
fn a_kept_placed_document_shows_the_updated_file() {
    if !in_own_process("color_settings::a_kept_placed_document_shows_the_updated_file") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let dir = fresh_dir("policy-placed-document-gone");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (part, document) = (dir.join("part.vectorcraft"), dir.join("whole.vectorcraft"));
    let (part, document) = (part.to_str().unwrap(), document.to_str().unwrap());
    let save_part = |width: u32| {
        let mut s = Session::new();
        exec(&mut s, "file.new", json!({"width": width, "height": 100}));
        rect(&mut s, 10.0, 10.0, 50.0, 50.0);
        exec(&mut s, "file.saveAs", json!({"path": part}));
    };
    // The content and the size of the placed document.
    let shown = |s: &Session| {
        let mut out = vec![];
        s.doc().unwrap().doc.walk(|n| {
            if let vectorcraft_doc::NodeKind::PlacedDocument(p) = &n.kind {
                out.push((p.key.clone(), p.width, p.height));
            }
        });
        out
    };
    save_part(100);
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded"}));
    exec(&mut s, "file.place", json!({"path": part, "link": true}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    exec(&mut s, "file.saveAs", json!({"path": document}));
    let saved = shown(&s);

    save_part(2500);
    let bytes = std::fs::read(document).unwrap();
    let mut read = read_for_open_asking(document, &bytes, Some(document.into()), &json!({}), true, false, true).unwrap();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    assert!(read.read_left());
    let mut with_file = session();
    with_file.prefs.update_links = "automatically".into();
    exec(&mut with_file, "document.open", json!({"path": document}));
    let updated = shown(&with_file);
    assert_eq!(updated.len(), 1);
    assert_ne!(updated, saved);

    std::fs::remove_file(part).unwrap();
    read.finish_read().unwrap();
    let r = open_read(&mut s, read).unwrap();
    assert_eq!(shown(&s), updated, "{r}");
    assert_eq!(r["updatedLinks"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["missingLinks"].as_array().unwrap().len(), 0, "{r}");
}

/// An answer is taken only while the question it answers stands: once Color Settings change the
/// working space so that the question goes away or names another working space, the answer is
/// refused and the file keeps waiting. Asked again, it takes the answer to the question it asks now.
#[test]
fn a_profile_answer_waits_for_the_question_it_answers() {
    if !in_own_process("color_settings::a_profile_answer_waits_for_the_question_it_answers") {
        return;
    }
    let _g = settings();
    let ProfileFiles { tagged, blue, blue0, .. } = &profile_files("profile-changed");
    let (blue, blue0) = (*blue, *blue0);
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"askMismatchOpen": true}));
    let bytes = std::fs::read(tagged).unwrap();
    let name = tagged.to_str().unwrap();
    let mut waiting = vectorcraft_engine::cmd::fileio::read_for_open_asking(name, &bytes, Some(name.into()), &json!({}), false, false, true).unwrap();
    assert_eq!(waiting.question().unwrap().working, cms::canonical_name(cms::SRGB));
    // The working space becomes the file's profile: the question is gone.
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    assert!(waiting.answer(ProfileChoice::Discard).is_err(), "the question it answers is gone");
    // Another working space: the question names it.
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::DISPLAY_P3}));
    let err = waiting.answer(ProfileChoice::Discard).unwrap_err().to_string();
    assert!(err.contains("the profile question changed since it was asked"), "{err}");
    assert_eq!(waiting.ask().unwrap().working, cms::canonical_name(cms::DISPLAY_P3));
    waiting.answer(ProfileChoice::Discard).unwrap();
    let mut opened = session();
    let r = vectorcraft_engine::cmd::fileio::open_read(&mut opened, waiting).unwrap();
    assert_eq!(r["profileChoice"]["choice"], "discard");
    assert_eq!((doc_profiles(&opened.doc().unwrap().doc).0, fill_of(&opened, blue)), (None, blue0));
}

/// Another profile loaded under the working space's name changes the question too, though it reads
/// the same: the answer is refused until the file asks again, and then converts to the new profile.
#[test]
fn a_profile_answer_waits_when_the_working_profile_is_replaced_under_its_name() {
    if !in_own_process("color_settings::a_profile_answer_waits_when_the_working_profile_is_replaced_under_its_name") {
        return;
    }
    const NAME: &str = "Swap RGB";
    let _g = restored_settings();
    let ProfileFiles { tagged, blue, .. } = &profile_files("profile-swapped");
    let dir = fresh_dir("swapped-working-rgb");
    let _reset = ColorSettingsReset { profile: Some(NAME), paths: vec![] };
    let mut s = session();
    let load = |s: &mut Session, builtin: &str| {
        let path = dir.join("working.icc");
        std::fs::write(&path, icc_profile_named(builtin, NAME).unwrap()).unwrap();
        assert_eq!(exec(s, "color.loadProfile", json!({"path": path}))["name"], NAME);
    };
    let bytes = std::fs::read(tagged).unwrap();
    let name = tagged.to_str().unwrap();
    let read = || vectorcraft_engine::cmd::fileio::read_for_open_asking(name, &bytes, Some(name.into()), &json!({}), false, false, true).unwrap();
    let converted = |mut file: vectorcraft_engine::cmd::fileio::ReadFile| {
        file.answer(ProfileChoice::Convert).unwrap();
        let mut opened = session();
        vectorcraft_engine::cmd::fileio::open_read(&mut opened, file).unwrap();
        fill_of(&opened, *blue)
    };
    load(&mut s, cms::DISPLAY_P3);
    exec(&mut s, "edit.colorSettings", json!({"rgb": NAME, "askMismatchOpen": true}));
    let in_p3 = converted(read());
    let mut waiting = read();
    let asked = waiting.question().unwrap();
    assert_eq!(asked.working, NAME);
    load(&mut s, cms::DISPLAY_P3);
    assert!(!waiting.question_changed(), "the same file again");
    load(&mut s, cms::PROPHOTO_RGB);
    assert_eq!(waiting.question().unwrap(), asked, "it reads the same");
    assert!(waiting.question_changed());
    let err = waiting.answer(ProfileChoice::Convert).unwrap_err().to_string();
    assert!(err.contains("the profile question changed since it was asked"), "{err}");
    assert_eq!(waiting.ask().unwrap(), asked);
    assert!(!waiting.question_changed(), "asked again");
    assert_ne!(converted(waiting), in_p3, "converted to the new profile");
}

/// Swatch conflicts are checked against the colors as the paste brings them: a global swatch whose
/// name and color match the destination's conflicts once the paste converts it, and pasting back
/// into its own document with conversion compares its swatches too.
#[test]
fn swatch_conflicts_follow_the_profile_conversion() {
    if !in_own_process("color_settings::swatch_conflicts_follow_the_profile_conversion") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    exec(&mut s, "swatch.new", json!({"name": "Brand", "color": "#3366cc", "global": true}));
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [r.0], "swatch": "Brand"}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    select(&mut s, &[r]);
    exec(&mut s, "edit.copy", json!({}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    exec(&mut s, "swatch.new", json!({"name": "Brand", "color": "#3366cc", "global": true}));
    let conflicts = |s: &mut Session, p: serde_json::Value| exec(s, "clipboard.conflicts", p)["swatches"].as_array().unwrap().len();
    assert_eq!(conflicts(&mut s, json!({})), 0, "the numbers are kept: the same color");
    assert_eq!(conflicts(&mut s, json!({"profileMismatch": "convert"})), 1, "converted, it differs");
    assert!(s.execute("clipboard.conflicts", &json!({"profileMismatch": "keep"})).is_err());
    // Back in the first document, under another working space, a converting paste compares too.
    exec(&mut s, "document.activate", json!({"index": 0}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": null}));
    assert_eq!(conflicts(&mut s, json!({})), 0);
    assert_eq!(conflicts(&mut s, json!({"profileMismatch": "convert"})), 1);
}

/// A paste is a mismatch only for the models the copied colors use: CMYK art from a document with
/// other RGB and CMYK profiles is a CMYK mismatch alone, and so is an artboard copied without art
/// whose background is CMYK.
#[test]
fn a_paste_mismatches_only_the_models_its_colors_use() {
    if !in_own_process("color_settings::a_paste_mismatches_only_the_models_its_colors_use") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    let ink = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [ink.0], "color": {"c": 20, "m": 40, "y": 60, "k": 10}}));
    exec(&mut s, "paint.setStroke", json!({"ids": [ink.0], "none": true}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB, "cmyk": cms::DEVICE_CMYK}));
    select(&mut s, &[ink]);
    exec(&mut s, "edit.copy", json!({}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let models = |s: &mut Session| -> Vec<String> {
        let r = exec(s, "clipboard.profileMismatch", json!({}));
        r["mismatches"].as_array().unwrap().iter().map(|m| m["model"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(models(&mut s), ["cmyk"]);
    exec(&mut s, "document.activate", json!({"index": 0}));
    exec(&mut s, "artboard.setProps", json!({"index": 0, "color": {"c": 0, "m": 100, "y": 0, "k": 0}}));
    exec(&mut s, "artboard.copy", json!({"index": 0}));
    exec(&mut s, "document.activate", json!({"index": 1}));
    assert_eq!(models(&mut s), ["cmyk"]);
}

/// An artboard copied without art from a document with another profile is a mismatch through its
/// background color, which converts with a paste that converts.
#[test]
fn a_pasted_artboard_background_converts() {
    if !in_own_process("color_settings::a_pasted_artboard_background_converts") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    exec(&mut s, "artboard.setProps", json!({"index": 0, "color": "#3366cc"}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    exec(&mut s, "artboard.copy", json!({"index": 0}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    assert_eq!(exec(&mut s, "clipboard.profileMismatch", json!({}))["mismatches"][0]["model"], "rgb");
    let r = exec(&mut s, "edit.paste", json!({"profileMismatch": "convert"}));
    let i = r["artboards"][0].as_u64().unwrap() as usize;
    let paper = s.doc().unwrap().doc.artboards[i].color.unwrap();
    let blue0 = vectorcraft_color::Color::from_hex("#3366cc").unwrap();
    let source = cms::for_document(Some(cms::WIDE_GAMUT_RGB), None);
    assert!(paper != blue0 && cms::delta_e2000(source.lab(&blue0), cms::working().lab(&paper)) < 1.0, "{blue0:?} → {paper:?}");
}

/// Paste compares the profiles the copied colors showed through with the destination's: a model
/// whose profile differs and whose colors the objects use is a mismatch (clipboard.profileMismatch).
/// Its colors keep their numbers or convert, as `profileMismatch` says, else as the policy says;
/// the reply lists what was done.
#[test]
fn paste_keeps_or_converts_colors_from_another_profile() {
    if !in_own_process("color_settings::paste_keeps_or_converts_colors_from_another_profile") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    let blue = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [blue.0], "color": "#3366cc"}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB, "cmyk": cms::DEVICE_CMYK}));
    select(&mut s, &[blue]);
    exec(&mut s, "edit.copy", json!({}));
    let blue0 = vectorcraft_color::Color::from_hex("#3366cc").unwrap();
    // Back in the same document: nothing to compare.
    assert_eq!(exec(&mut s, "clipboard.profileMismatch", json!({}))["mismatches"], json!([]));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = exec(&mut s, "clipboard.profileMismatch", json!({}));
    // Only RGB: the objects use no CMYK color.
    let srgb = cms::canonical_name(cms::SRGB);
    assert_eq!(
        r["mismatches"],
        json!([{"model": "rgb", "clipboard": cms::WIDE_GAMUT_RGB, "document": srgb, "default": "preserveNumbers", "convertible": true}])
    );
    let pasted = |s: &mut Session, p: serde_json::Value| {
        let r = exec(s, "edit.paste", p);
        let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
        let c = s.doc().unwrap().doc.node(id).and_then(|n| n.appearance.fill()).and_then(|f| f.paint.color()).unwrap();
        (r, c)
    };
    let (r, kept) = pasted(&mut s, json!({}));
    assert_eq!(kept, blue0, "the policy (Preserve Embedded Profiles) keeps the numbers");
    assert_eq!(r["profileMismatch"][0]["choice"], "preserveNumbers");
    let (r, moved) = pasted(&mut s, json!({"profileMismatch": "convert"}));
    assert_eq!(r["profileMismatch"][0]["choice"], "convert");
    let source = cms::for_document(Some(cms::WIDE_GAMUT_RGB), None);
    assert!(moved != blue0 && cms::delta_e2000(source.lab(&blue0), cms::working().lab(&moved)) < 1.0, "{blue0:?} → {moved:?}");
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    assert_eq!(exec(&mut s, "clipboard.profileMismatch", json!({}))["mismatches"][0]["default"], "convert");
    let (_, by_policy) = pasted(&mut s, json!({}));
    assert_eq!(by_policy, moved, "Convert to Working Space converts");
    let (_, numbers) = pasted(&mut s, json!({"profileMismatch": "preserveNumbers"}));
    assert_eq!(numbers, blue0);
    for bad in [json!({"profileMismatch": "keep"}), json!({"profileMismatch": true})] {
        assert!(s.execute("edit.paste", &bad).is_err(), "{bad}");
    }
    // A drag from the first document follows the policy too.
    let source = s.documents()[0].uid;
    let r = exec(&mut s, "edit.dropSelection", json!({"sourceDocument": source, "ids": [blue.0], "grab": [5, 5], "at": [50, 50]}));
    let dropped = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
    let c = s.doc().unwrap().doc.node(dropped).and_then(|n| n.appearance.fill()).and_then(|f| f.paint.color()).unwrap();
    assert_eq!(c, moved, "dropped colors convert under Convert to Working Space");
    // A destination assigned the source's profile has nothing to compare.
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    assert_eq!(exec(&mut s, "clipboard.profileMismatch", json!({}))["mismatches"], json!([]));
    let (r, same) = pasted(&mut s, json!({}));
    assert!(r.get("profileMismatch").is_none());
    assert_eq!(same, blue0);
}

/// Into a document in CMYK mode, RGB colors from another profile take the profile step first and
/// then become CMYK through the document's color settings: Preserve Numbers separates the copied
/// numbers, Convert separates the converted color, and the reply still reports the profile choice.
#[test]
fn a_paste_into_a_cmyk_document_separates_after_the_profile_step() {
    if !in_own_process("color_settings::a_paste_into_a_cmyk_document_separates_after_the_profile_step") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    let blue = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [blue.0], "color": "#3366cc"}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    select(&mut s, &[blue]);
    exec(&mut s, "edit.copy", json!({}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    exec(&mut s, "object.convertDocumentColorMode", json!({"mode": "cmyk"}));
    let blue0 = Color::from_hex("#3366cc").unwrap();
    let separated = |c: Color| {
        let cms = cms::active();
        cms.convert(&c, cms::Model::Cmyk, cms.settings().intent)
    };
    let pasted = |s: &mut Session, p: serde_json::Value| {
        let r = exec(s, "edit.paste", p);
        let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
        let c = s.doc().unwrap().doc.node(id).and_then(|n| n.appearance.fill()).and_then(|f| f.paint.color()).unwrap();
        (r, c)
    };
    let (r, kept) = pasted(&mut s, json!({"profileMismatch": "preserveNumbers"}));
    assert_eq!(r["profileMismatch"][0]["choice"], "preserveNumbers");
    assert_eq!(kept, separated(blue0), "the copied numbers, separated");
    let (r, moved) = pasted(&mut s, json!({"profileMismatch": "convert"}));
    assert_eq!(r["profileMismatch"][0]["choice"], "convert");
    assert!(matches!(moved, Color::Cmyk { .. }), "{moved:?}");
    assert_ne!(moved, kept, "the converted color separates differently from the copied numbers");
}

/// A spot ink with its tints mixed from an RGB color keeps that color when a paste converts its CMYK
/// color from another profile.
#[test]
fn a_paste_that_converts_a_cmyk_ink_keeps_the_rgb_color_of_its_tints() {
    if !in_own_process("color_settings::a_paste_that_converts_a_cmyk_ink_keeps_the_rgb_color_of_its_tints") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (ink, rgb) = (Color::cmyk(0.2, 0.9, 0.4, 0.1), Color::rgb(0.9, 0.1, 0.5));
    let mut s = session();
    exec(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    exec(&mut s, "swatch.new", json!({"name": "Ink", "color": ink, "spot": true}));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).set_tint_source("Ink", rgb);
    let art = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [art.0], "swatch": "Ink", "tint": 50}));
    exec(&mut s, "paint.setStroke", json!({"ids": [art.0], "swatch": "Ink"}));
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK}));
    select(&mut s, &[art]);
    exec(&mut s, "edit.copy", json!({}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    let r = exec(&mut s, "edit.paste", json!({"profileMismatch": "convert"}));
    let d = &s.doc().unwrap().doc;
    let pasted = &d.node(vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap())).unwrap().appearance;
    let converted = d.swatch("Ink").unwrap().paint.color().unwrap();
    assert!(converted != ink && matches!(converted, Color::Cmyk { .. }), "{converted:?}");
    assert_eq!(pasted.stroke().unwrap().paint.color(), Some(converted));
    assert_eq!(pasted.fill_paint().color(), Some(rgb.tinted(0.5)));
    assert_eq!(d.tint_paint("Ink", 0.3).and_then(|p| p.color()), Some(rgb.tinted(0.3)), "a new tint");
}

/// An RGB profile mismatch converts a spot ink's tint source before making its tints.
#[test]
fn a_paste_into_cmyk_converts_the_rgb_source_of_a_spot_inks_tints() {
    if !in_own_process("color_settings::a_paste_into_cmyk_converts_the_rgb_source_of_a_spot_inks_tints") {
        return;
    }
    use vectorcraft_color::Paint;

    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (ink, rgb) = (Color::cmyk(0.2, 0.9, 0.4, 0.1), Color::rgb(0.7, 0.2, 0.5));
    let mut s = session();
    let new_doc = json!({"width": 100, "height": 100, "colorMode": "cmyk"});
    exec(&mut s, "file.new", new_doc.clone());
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    exec(&mut s, "swatch.new", json!({"name": "Ink", "color": ink, "spot": true}));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).set_tint_source("Ink", rgb);
    let art = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [art.0], "swatch": "Ink", "tint": 50}));
    exec(
        &mut s,
        "paint.setStroke",
        json!({"ids": [art.0], "gradient": {"kind": "linear", "stops": [
            {"offset": 0, "swatch": "Ink", "tint": 50}, {"offset": 1, "swatch": "Ink"}
        ]}}),
    );
    select(&mut s, &[art]);
    exec(&mut s, "edit.copy", json!({}));
    exec(&mut s, "file.new", new_doc);
    let r = exec(&mut s, "edit.paste", json!({"profileMismatch": {"rgb": "convert"}}));
    assert_eq!(r["profileMismatch"][0]["model"], "rgb");
    assert_eq!(r["profileMismatch"][0]["choice"], "convert");

    let source = cms::for_document(Some(cms::WIDE_GAMUT_RGB), None);
    let rgb_converted = source.convert_into(&cms::working(), &rgb, cms::working_settings().intent);
    assert_ne!(rgb_converted, rgb);
    let d = &s.doc().unwrap().doc;
    let pasted = &d.node(vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap())).unwrap().appearance;
    assert_eq!(pasted.fill_paint().color(), Some(rgb_converted.tinted(0.5)));
    assert_eq!(d.tint_paint("Ink", 0.3).and_then(|p| p.color()), Some(rgb_converted.tinted(0.3)));
    let Paint::Gradient(g) = &pasted.stroke().unwrap().paint else { panic!("a gradient stroke") };
    let stop = &g.gradient.stops[0];
    assert_eq!((stop.color, stop.tint_source()), (rgb_converted.tinted(0.5), Some(rgb_converted)));
}

/// A drag between documents is a paste for Profile Mismatches: clipboard.profileMismatch with
/// `sourceDocument` and `ids` lists what the drop brings, edit.dropSelection takes `profileMismatch`
/// and reports what it did, and a wrong choice drops nothing.
#[test]
fn a_drop_takes_the_profile_mismatch_choice() {
    if !in_own_process("color_settings::a_drop_takes_the_profile_mismatch_choice") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    let blue = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [blue.0], "color": "#3366cc"}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    let source = s.documents()[0].uid;
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let blue0 = vectorcraft_color::Color::from_hex("#3366cc").unwrap();
    assert_eq!(exec(&mut s, "clipboard.profileMismatch", json!({}))["mismatches"], json!([]), "the clipboard is empty");
    let dragged = json!({"sourceDocument": source, "ids": [blue.0]});
    let srgb = cms::canonical_name(cms::SRGB);
    assert_eq!(
        exec(&mut s, "clipboard.profileMismatch", dragged.clone())["mismatches"],
        json!([{"model": "rgb", "clipboard": cms::WIDE_GAMUT_RGB, "document": srgb, "default": "preserveNumbers", "convertible": true}])
    );
    for bad in [json!({"sourceDocument": source}), json!({"ids": [blue.0]}), json!({"sourceDocument": 999_999, "ids": [blue.0]})] {
        assert!(s.execute("clipboard.profileMismatch", &bad).is_err(), "{bad}");
    }
    let dropped = |s: &mut Session, choice: Option<&str>| {
        let mut p = json!({"sourceDocument": source, "ids": [blue.0], "grab": [5, 5], "at": [50, 50]});
        if let Some(c) = choice {
            p["profileMismatch"] = json!(c);
        }
        let r = exec(s, "edit.dropSelection", p);
        let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
        (r, s.doc().unwrap().doc.node(id).and_then(|n| n.appearance.fill()).and_then(|f| f.paint.color()).unwrap())
    };
    let (r, kept) = dropped(&mut s, None);
    assert_eq!((kept, &r["profileMismatch"][0]["choice"]), (blue0, &json!("preserveNumbers")), "the policy keeps the numbers");
    let (r, moved) = dropped(&mut s, Some("convert"));
    assert_eq!(r["profileMismatch"][0]["choice"], "convert");
    let from = cms::for_document(Some(cms::WIDE_GAMUT_RGB), None);
    assert!(moved != blue0 && cms::delta_e2000(from.lab(&blue0), cms::working().lab(&moved)) < 1.0, "{blue0:?} → {moved:?}");
    let objects = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    let before = objects(&s);
    let bad = json!({"sourceDocument": source, "ids": [blue.0], "grab": [5, 5], "at": [50, 50], "profileMismatch": "keep"});
    assert!(s.execute("edit.dropSelection", &bad).is_err());
    assert_eq!(objects(&s), before, "a refused choice drops nothing");
}

/// `assignProfile` beside another choice than `assign` is refused with a message that says it goes
/// with `assign` only.
#[test]
fn assign_profile_goes_with_assign_only() {
    if !in_own_process("color_settings::assign_profile_goes_with_assign_only") {
        return;
    }
    let _g = settings();
    let ProfileFiles { tagged, .. } = &profile_files("profile-assign-only");
    let err = open_with(tagged, json!({"profileChoice": "discard", "assignProfile": cms::DISPLAY_P3})).0.unwrap_err();
    assert!(err.contains("`assignProfile` goes with `profileChoice`: \"assign\" only"), "{err}");
}

/// `profileMismatch: {rgb?, cmyk?}` gives each model its own choice, and a model left out follows
/// its policy; a key other than rgb and cmyk, or a value other than the two choices, is refused and
/// pastes nothing.
#[test]
fn paste_takes_a_choice_for_each_model() {
    if !in_own_process("color_settings::paste_takes_a_choice_for_each_model") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    let both = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [both.0], "color": "#3366cc"}));
    exec(&mut s, "paint.setStroke", json!({"ids": [both.0], "color": {"c": 20, "m": 40, "y": 60, "k": 10}}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB, "cmyk": cms::DEVICE_CMYK}));
    let stroke_of = |s: &Session, id: vectorcraft_doc::NodeId| {
        s.doc().unwrap().doc.node(id).and_then(|n| n.appearance.stroke()).and_then(|f| f.paint.color()).unwrap()
    };
    let ink0 = stroke_of(&s, both);
    select(&mut s, &[both]);
    exec(&mut s, "edit.copy", json!({}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "convert"}));
    let blue0 = vectorcraft_color::Color::from_hex("#3366cc").unwrap();
    let pasted = |s: &mut Session, choice: serde_json::Value| {
        let r = exec(s, "edit.paste", json!({ "profileMismatch": choice }));
        let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
        let fill = s.doc().unwrap().doc.node(id).and_then(|n| n.appearance.fill()).and_then(|f| f.paint.color()).unwrap();
        let picked = |model: &str| r["profileMismatch"].as_array().unwrap().iter().find(|m| m["model"] == model).map(|m| m["choice"].clone());
        (fill, stroke_of(s, id), picked("rgb"), picked("cmyk"))
    };
    // The CMYK policy (Convert to Working Space) converts the stroke from Device CMYK into the
    // working CMYK space, as a paste that leaves both models to their policies does.
    let (_, ink, rgb_policy, cmyk_policy) = pasted(&mut s, serde_json::Value::Null);
    assert_eq!((rgb_policy, &cmyk_policy), (Some(json!("preserveNumbers")), &Some(json!("convert"))));
    let device = cms::for_document(None, Some(cms::DEVICE_CMYK));
    assert!(ink != ink0 && cms::delta_e2000(device.lab(&ink0), cms::working().lab(&ink)) < 2.0, "{ink0:?} → {ink:?}");
    let converted_ink = ink;
    let (fill, ink, rgb, cmyk) = pasted(&mut s, json!({"rgb": "convert"}));
    assert_eq!((rgb, &cmyk, ink), (Some(json!("convert")), &cmyk_policy, converted_ink), "CMYK follows its policy");
    let source = cms::for_document(Some(cms::WIDE_GAMUT_RGB), None);
    assert!(fill != blue0 && cms::delta_e2000(source.lab(&blue0), cms::working().lab(&fill)) < 1.0, "{blue0:?} → {fill:?}");
    let (fill, ink, rgb, cmyk) = pasted(&mut s, json!({"cmyk": "preserveNumbers"}));
    assert_eq!((fill, ink, rgb, cmyk), (blue0, ink0, Some(json!("preserveNumbers")), Some(json!("preserveNumbers"))), "the inks keep their values");
    let objects = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    let before = objects(&s);
    for bad in [json!({"lab": "convert"}), json!({"rgb": "keep"}), json!({"rgb": 1}), json!([]), json!(true)] {
        assert!(s.execute("edit.paste", &json!({ "profileMismatch": bad })).is_err(), "{bad}");
        assert!(s.execute("clipboard.conflicts", &json!({ "profileMismatch": bad })).is_err(), "{bad}");
    }
    assert_eq!(objects(&s), before, "a refused choice pastes nothing");
}

/// The fill color of the first object a paste reply `r` names, in the active document.
#[allow(clippy::unwrap_used, reason = "a test helper: a reply without objects fails the test")]
fn pasted_fill(s: &Session, r: &serde_json::Value) -> vectorcraft_color::Color {
    fill_of(s, vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap()))
}

/// A CMYK profile whose Relative Colorimetric table separates black into an infinite amount of
/// black ink, so its black point can't be measured. Colors that take under 80% black get none.
fn cmyk_without_measurable_black() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut bytes = cms::icc_bytes(cms::GENERIC_CMYK)?.to_vec();
    let word = |bytes: &[u8], at: usize| Ok::<_, std::array::TryFromSliceError>(u32::from_be_bytes(bytes[at..at + 4].try_into()?) as usize);
    let count = word(&bytes, 128)?;
    let entry = (0..count).map(|i| 132 + 12 * i).find(|at| bytes[*at..].starts_with(b"B2A1")).ok_or("the profile has no B2A1 tag")?;
    let (start, size) = (word(&bytes, entry + 4)?, word(&bytes, entry + 8)?);
    let mut table = bytes[start..start + size].to_vec();
    // The ink curves move to the end of a copy of the table: three that change nothing, and
    // (100k - 80)^100 for black ink.
    let curves = u32::try_from(table.len())?;
    table[28..32].copy_from_slice(&curves.to_be_bytes());
    table.extend(b"curv\0\0\0\0\0\0\0\0".repeat(3));
    table.extend(b"para\0\0\0\0\0\x01\0\0");
    for value in [100i32, 100, -80] {
        table.extend((value << 16).to_be_bytes());
    }
    let place = [u32::try_from(bytes.len())?, u32::try_from(table.len())?];
    bytes[entry + 4..entry + 12].copy_from_slice(&place.map(u32::to_be_bytes).concat());
    bytes.extend(table);
    let size = u32::try_from(bytes.len())?;
    bytes[..4].copy_from_slice(&size.to_be_bytes());
    Ok(bytes)
}

#[test]
fn open_revert_and_paste_report_skipped_cmyk_black_point_compensation() {
    if !in_own_process("color_settings::open_revert_and_paste_report_skipped_cmyk_black_point_compensation") {
        return;
    }
    const SOURCE: &str = "Test Complete CMYK";
    const DEST: &str = "Test CMYK Without Measurable Black";
    let _g = settings();
    let _reset_source = ColorSettingsReset { profile: Some(SOURCE), paths: vec![] };
    let _reset_dest = ColorSettingsReset { profile: Some(DEST), paths: vec![] };
    let dir = fresh_dir("cmyk-compensation-unavailable");
    let path = dir.join("tagged.vectorcraft");
    let source = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    let dest = cmyk_without_measurable_black().unwrap();
    cms::register_icc(&source, Some(SOURCE.into())).unwrap();
    cms::register_icc(&dest, Some(DEST.into())).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": DEST, "intent": "relative", "bpc": true, "cmykPolicy": "convert"}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    exec(&mut s, "edit.assignProfile", json!({"cmyk": SOURCE}));
    let id = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [id.0], "color": {"c": 1, "m": 0, "y": 0, "k": 0}}));
    let original = fill_of(&s, id);
    exec(&mut s, "file.saveAs", json!({"path": path.to_str().unwrap()}));
    select(&mut s, &[id]);
    exec(&mut s, "edit.copy", json!({}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));

    let intent = cms::Intent::RelativeColorimetric;
    let without_bpc = cms::Cms::new(&cms::ColorSettings { bpc: false, ..cms::ColorSettings::default() }).unwrap();
    let expected = without_bpc.with_cmyk_icc(&source).unwrap().convert_into(&without_bpc.with_cmyk_icc(&dest).unwrap(), &original, intent);
    let warns_bpc = |warning: &serde_json::Value| warning.as_str().is_some_and(|w| w.contains("without black-point compensation"));
    let paste = exec(&mut s, "edit.paste", json!({}));
    assert_eq!(pasted_fill(&s, &paste), expected);
    assert_eq!(paste["profileMismatch"][0]["blackPointCompensationSkipped"], true);
    assert!(warns_bpc(&paste["warning"]), "{paste}");
    let keep = exec(&mut s, "edit.paste", json!({"profileMismatch": "preserveNumbers"}));
    assert_eq!(pasted_fill(&s, &keep), original);
    assert!(keep.get("warning").is_none(), "{keep}");
    let (opened, mut reopened) = open_with(&path, json!({}));
    let opened = opened.unwrap();
    assert_eq!(fill_of(&reopened, id), expected);
    assert!(opened["warnings"].as_array().unwrap().iter().any(warns_bpc), "{opened}");

    exec(&mut reopened, "paint.setFill", json!({"ids": [id.0], "color": "#000000"}));
    let reverted = exec(&mut reopened, "file.revert", json!({"confirmed": true}));
    assert_eq!(fill_of(&reopened, id), expected);
    assert!(reverted["warnings"].as_array().unwrap().iter().any(warns_bpc), "{reverted}");
}

#[test]
fn gradient_mesh_warns_when_cmyk_black_point_compensation_is_skipped() {
    if !in_own_process("color_settings::gradient_mesh_warns_when_cmyk_black_point_compensation_is_skipped") {
        return;
    }
    use image::ImageEncoder as _;
    use vectorcraft_doc::{NodeId, NodeKind};

    const DEST: &str = "Test Mesh CMYK Without Measurable Black";
    let _g = settings();
    let _reset = ColorSettingsReset { profile: Some(DEST), paths: vec![] };
    let dir = fresh_dir("mesh-compensation-unavailable");
    let dest = cmyk_without_measurable_black().unwrap();
    cms::register_icc(&dest, Some(DEST.into())).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": DEST, "intent": "relative", "bpc": true}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    let without_bpc = cms::Cms::new(&cms::ColorSettings { bpc: false, ..cms::ColorSettings::default() }).unwrap().with_cmyk_icc(&dest).unwrap();
    let multi_path = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.edit("Add subpath", |d, _| {
        let NodeKind::Path { path, .. } = &mut d.node_mut(multi_path).unwrap().kind else { panic!("expected a path") };
        path.subpaths.push(path.subpaths[0].clone());
        Ok(())
    })
    .unwrap();
    let intent = cms::Intent::RelativeColorimetric;
    let rgb = [50u8, 200, 50];
    let values = rgb.map(|v| f32::from(v) / 255.0);
    for profile in [None, Some(cms::DISPLAY_P3)] {
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
        if let Some(name) = profile {
            encoder.set_icc_profile(cms::icc_bytes(name).unwrap().to_vec()).unwrap();
        }
        encoder.write_image(&rgb, 1, 1, image::ExtendedColorType::Rgb8).unwrap();
        let path = dir.join("image.png");
        std::fs::write(&path, bytes).unwrap();
        let placed = exec(&mut s, "file.place", json!({"path": path.to_str().unwrap(), "link": false}));
        let id = NodeId(placed["ids"][0].as_u64().unwrap());
        let result = exec(&mut s, "object.mesh.create", json!({"ids": [id.0, multi_path.0], "rows": 1, "cols": 1}));
        let [compensation, skipped] = result["warningDetails"].as_array().unwrap().as_slice() else { panic!("two warnings: {result}") };
        assert!(compensation.as_str().unwrap().contains("without black-point compensation"), "{result}");
        assert_eq!(*skipped, result["skipped"][0]["reason"]);
        assert_eq!(result["warning"], format!("{}; {}", compensation.as_str().unwrap(), skipped.as_str().unwrap()));
        let [c, m, y, k] = match profile {
            Some(name) => {
                let source = cms::IccProfile::from_bytes(None, &cms::icc_bytes(name).unwrap()).unwrap();
                without_bpc.profile_to_cmyk(&source, &values, intent).unwrap()
            }
            None => without_bpc.assumed_srgb_to_cmyk(values, intent),
        };
        let id = NodeId(result["ids"][0].as_u64().unwrap());
        let NodeKind::Mesh(mesh) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected a mesh") };
        assert_eq!(mesh.points[0].color, Color::cmyk(c, m, y, k), "{profile:?}");
    }
}

/// A document assigned a profile that was removed since draws through the working space, and its
/// copied colors come from the working space too: pasted into a document with another profile, they
/// convert from it as `profileMismatch` says.
#[test]
fn a_removed_assigned_profile_pastes_as_the_working_space() {
    if !in_own_process("color_settings::a_removed_assigned_profile_pastes_as_the_working_space") {
        return;
    }
    const NAME: &str = "Removed Wide RGB";
    let _g = settings();
    let _reset = ColorSettingsReset { profile: Some(NAME), paths: vec![] };
    cms::register_icc(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap(), Some(NAME.into())).unwrap();
    let mut s = session();
    let blue = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [blue.0], "color": "#3366cc"}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": NAME}));
    exec(&mut s, "color.removeProfile", json!({"name": NAME}));
    select(&mut s, &[blue]);
    exec(&mut s, "edit.copy", json!({}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
    let m = exec(&mut s, "clipboard.profileMismatch", json!({}))["mismatches"][0].clone();
    assert_eq!((&m["clipboard"], &m["convertible"]), (&json!(cms::canonical_name(cms::SRGB)), &json!(true)), "{m}");
    let r = exec(&mut s, "edit.paste", json!({"profileMismatch": "convert"}));
    assert_eq!(r["profileMismatch"][0]["choice"], "convert");
    let (blue0, moved) = (vectorcraft_color::Color::from_hex("#3366cc").unwrap(), pasted_fill(&s, &r));
    let p3 = cms::for_document(Some(cms::DISPLAY_P3), None);
    assert!(moved != blue0 && cms::delta_e2000(cms::working().lab(&blue0), p3.lab(&moved)) < 1.0, "{blue0:?} → {moved:?}");
}

/// Colors copied from a document whose profile was removed after the copy can't convert: the
/// mismatch says so (convertible false, and default preserveNumbers under a converting policy), and
/// a paste that asks to convert keeps their numbers.
#[test]
fn colors_from_a_profile_removed_after_the_copy_keep_their_numbers() {
    if !in_own_process("color_settings::colors_from_a_profile_removed_after_the_copy_keep_their_numbers") {
        return;
    }
    const NAME: &str = "Copied Wide RGB";
    let _g = settings();
    let _reset = ColorSettingsReset { profile: Some(NAME), paths: vec![] };
    cms::register_icc(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap(), Some(NAME.into())).unwrap();
    let mut s = session();
    let blue = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [blue.0], "color": "#3366cc"}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": NAME}));
    select(&mut s, &[blue]);
    exec(&mut s, "edit.copy", json!({}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    let m = exec(&mut s, "clipboard.profileMismatch", json!({}))["mismatches"][0].clone();
    assert_eq!((&m["default"], &m["convertible"]), (&json!("convert"), &json!(true)), "both profiles are here: {m}");
    exec(&mut s, "color.removeProfile", json!({"name": NAME}));
    let m = exec(&mut s, "clipboard.profileMismatch", json!({}))["mismatches"][0].clone();
    assert_eq!((&m["clipboard"], &m["default"], &m["convertible"]), (&json!(NAME), &json!("preserveNumbers"), &json!(false)), "{m}");
    let r = exec(&mut s, "edit.paste", json!({"profileMismatch": "convert"}));
    assert_eq!(r["profileMismatch"][0]["choice"], "preserveNumbers");
    assert_eq!(pasted_fill(&s, &r), vectorcraft_color::Color::from_hex("#3366cc").unwrap());
}

/// Into a document in CMYK mode, colors whose source profile was removed after the copy skip the
/// profile step and still become CMYK: the mismatch says they can't convert, and the paste keeps
/// their numbers and separates them through the document's color settings.
#[test]
fn colors_from_a_removed_profile_still_separate_into_a_cmyk_document() {
    if !in_own_process("color_settings::colors_from_a_removed_profile_still_separate_into_a_cmyk_document") {
        return;
    }
    const NAME: &str = "Separated Wide RGB";
    let _g = settings();
    let _reset = ColorSettingsReset { profile: Some(NAME), paths: vec![] };
    cms::register_icc(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap(), Some(NAME.into())).unwrap();
    let mut s = session();
    let blue = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [blue.0], "color": "#3366cc"}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": NAME}));
    select(&mut s, &[blue]);
    exec(&mut s, "edit.copy", json!({}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    exec(&mut s, "object.convertDocumentColorMode", json!({"mode": "cmyk"}));
    exec(&mut s, "color.removeProfile", json!({"name": NAME}));
    let m = exec(&mut s, "clipboard.profileMismatch", json!({}))["mismatches"][0].clone();
    assert_eq!((&m["clipboard"], &m["convertible"]), (&json!(NAME), &json!(false)), "{m}");
    let r = exec(&mut s, "edit.paste", json!({"profileMismatch": "convert"}));
    assert_eq!(r["profileMismatch"][0]["choice"], "preserveNumbers");
    let blue0 = vectorcraft_color::Color::from_hex("#3366cc").unwrap();
    let cms = cms::active();
    let separated = cms.convert(&blue0, cms::Model::Cmyk, cms.settings().intent);
    assert!(matches!(separated, vectorcraft_color::Color::Cmyk { .. }), "{separated:?}");
    assert_eq!(pasted_fill(&s, &r), separated);
}

/// Paste on All Artboards leaves copied artboards behind, so their backgrounds raise no mismatch for
/// it: clipboard.profileMismatch with allArtboards lists none, and the paste reports none. A plain
/// paste, which brings the artboard, still lists the background's model.
#[test]
fn paste_on_all_artboards_leaves_artboard_backgrounds_out() {
    if !in_own_process("color_settings::paste_on_all_artboards_leaves_artboard_backgrounds_out") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    let ink = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [ink.0], "color": {"c": 20, "m": 40, "y": 60, "k": 10}}));
    exec(&mut s, "paint.setStroke", json!({"ids": [ink.0], "none": true}));
    exec(&mut s, "artboard.setProps", json!({"index": 0, "color": "#3366cc"}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    exec(&mut s, "artboard.copy", json!({"index": 0}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let models = |s: &mut Session, p: serde_json::Value| exec(s, "clipboard.profileMismatch", p)["mismatches"].as_array().unwrap().len();
    assert_eq!(models(&mut s, json!({})), 1, "a plain paste brings the RGB background");
    assert_eq!(models(&mut s, json!({"allArtboards": true})), 0);
    assert!(s.execute("clipboard.profileMismatch", &json!({"allArtboards": "yes"})).is_err());
    let r = exec(&mut s, "edit.pasteOnAllArtboards", json!({"profileMismatch": "convert"}));
    assert!(r.get("profileMismatch").is_none(), "{r}");
}

/// The swatch conflicts Paste on All Artboards raises leave copied artboard backgrounds out, as the
/// paste does: pasting back into the document the objects came from, where only the RGB background
/// of the copied artboard now has another profile, converts nothing for it, so its edited CMYK
/// swatch raises no conflict. A plain paste, which brings the background and converts it, compares
/// the swatches and lists the edited one.
#[test]
fn swatch_conflicts_on_all_artboards_leave_artboard_backgrounds_out() {
    if !in_own_process("color_settings::swatch_conflicts_on_all_artboards_leave_artboard_backgrounds_out") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    exec(&mut s, "swatch.new", json!({"name": "Brand", "color": {"c": 20, "m": 40, "y": 60, "k": 10}, "global": true}));
    let ink = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [ink.0], "swatch": "Brand"}));
    exec(&mut s, "paint.setStroke", json!({"ids": [ink.0], "none": true}));
    exec(&mut s, "artboard.setProps", json!({"index": 0, "color": "#3366cc"}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    exec(&mut s, "artboard.copy", json!({"index": 0}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": null}));
    exec(&mut s, "swatch.edit", json!({"name": "Brand", "color": {"c": 60, "m": 40, "y": 20, "k": 0}}));
    let conflicts = |s: &mut Session, p: serde_json::Value| exec(s, "clipboard.conflicts", p)["swatches"].as_array().unwrap().len();
    assert_eq!(conflicts(&mut s, json!({"profileMismatch": "convert"})), 1, "a plain paste converts the RGB background");
    assert_eq!(conflicts(&mut s, json!({"profileMismatch": "convert", "allArtboards": true})), 0);
    assert_eq!(conflicts(&mut s, json!({"profileMismatch": "convert", "allArtboards": false})), 1);
    for bad in [json!("yes"), json!(1), json!(null)] {
        assert!(s.execute("clipboard.conflicts", &json!({ "allArtboards": bad })).is_err(), "{bad}");
    }
    let r = exec(&mut s, "edit.pasteOnAllArtboards", json!({"profileMismatch": "convert"}));
    assert!(r.get("profileMismatch").is_none(), "{r}");
}

/// A converting paste back into the document the objects came from (its profile changed since the
/// copy) still takes its image blobs as the document's own: an image whose blob under its key
/// changed since keeps that key, and so shows the document's blob.
#[test]
fn a_converting_paste_into_its_own_document_keeps_its_image_keys() {
    if !in_own_process("color_settings::a_converting_paste_into_its_own_document_keeps_its_image_keys") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    let blue = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    exec(&mut s, "paint.setFill", json!({"ids": [blue.0], "color": "#3366cc"}));
    let blob = |b: u8| vectorcraft_doc::ImageBlob::png(vec![b; 8]);
    let image = s
        .edit("Place", |d, _| {
            d.images.insert("pic".into(), blob(1));
            let id = d.alloc_id();
            let im = vectorcraft_doc::ImageObject {
                key: "pic".into(),
                width: 4,
                height: 4,
                xf: Affine::translate((20.0, 0.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            d.insert(d.default_layer(), 0, vectorcraft_doc::Node::new(id, vectorcraft_doc::NodeKind::Image(Box::new(im))))?;
            Ok(id)
        })
        .unwrap();
    select(&mut s, &[blue, image]);
    exec(&mut s, "edit.copy", json!({}));
    s.edit("Replace Image", |d, _| {
        d.images.insert("pic".into(), blob(2));
        Ok(())
    })
    .unwrap();
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::WIDE_GAMUT_RGB}));
    let r = exec(&mut s, "edit.paste", json!({"profileMismatch": "convert"}));
    assert_eq!(r["profileMismatch"][0]["choice"], "convert");
    let doc = &s.doc().unwrap().doc;
    let keys: Vec<String> = r["ids"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|id| match &doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap()))?.kind {
            vectorcraft_doc::NodeKind::Image(im) => Some(im.key.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(keys, ["pic"]);
    assert_eq!(doc.images.len(), 1, "no copy of the old blob");
}

/// A 16 × 16 CMYK TIFF of 100% magenta at 72 ppi, with the ICC profile `icc` when given.
fn magenta_cmyk_tiff(icc: Option<&[u8]>) -> Vec<u8> {
    cmyk_tiff(16, [0, 255, 0, 0], icc)
}

/// A `side` × `side` CMYK TIFF of the ink amounts `inks` at 72 ppi, with the ICC profile `icc` when
/// given.
#[allow(clippy::unwrap_used, reason = "a test helper: a TIFF that can't be written fails the test")]
fn cmyk_tiff(side: u32, inks: [u8; 4], icc: Option<&[u8]>) -> Vec<u8> {
    use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
    let inks = inks.repeat(side as usize * side as usize);
    let image = Image { width: side, height: side, data: &inks, photometric: Photometric::Separated, samples: 4, bits: 8, alpha: false };
    write(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc, xmp: None }).unwrap()
}

/// The images of the document in front.
#[allow(clippy::unwrap_used, reason = "a test helper: a session without a document fails the test")]
fn image_nodes(s: &Session) -> Vec<vectorcraft_doc::Node> {
    let mut out = Vec::new();
    s.doc().unwrap().doc.walk(|n| {
        if matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)) {
            out.push(n.clone());
        }
    });
    out
}

/// The color the middle of the 16 × 16 pt document `d` draws in, with `r`.
fn middle_color(r: &mut Renderer, d: &vectorcraft_doc::Document) -> [i32; 3] {
    let px = r.render(d, 16, 16, Affine::IDENTITY, &RenderOptions::default()).pixels;
    let at = (8 * 16 + 8) * 4;
    [px[at], px[at + 1], px[at + 2]].map(i32::from)
}

/// `got` is within 3 of `want` in each channel.
fn near_rgb(got: [i32; 3], want: [i32; 3]) -> bool {
    got.iter().zip(want).all(|(g, w)| (g - w).abs() <= 3)
}

/// A CMYK TIFF opened, or made a template of, while the CMYK policy is Preserve Embedded Profiles
/// shows its inks through the CMYK profile it embeds, as the color settings convert with that
/// profile, and keeps its bytes, inks and profile; the document is not assigned the profile. The
/// choice is saved and read back, and copied with the image. The same file opened with Preserve
/// Numbers, an untagged one and one whose profile can't convert show the inks through the working
/// CMYK profile. Both ways of showing one image's pixels are kept apart, and
/// a new working CMYK profile changes only the images that show through it.
#[test]
fn a_cmyk_tiff_opened_with_preserve_embedded_profiles_shows_its_inks_through_its_profile() {
    if !in_own_process("color_settings::a_cmyk_tiff_opened_with_preserve_embedded_profiles_shows_its_inks_through_its_profile") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("embedded-cmyk-tiff");
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    std::fs::create_dir_all(&dir).unwrap();
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let (tagged, untagged, unusable, saved) =
        (dir.join("tagged.tif"), dir.join("untagged.tif"), dir.join("unusable.tif"), dir.join("saved.vectorcraft"));
    std::fs::write(&tagged, magenta_cmyk_tiff(Some(&icc))).unwrap();
    std::fs::write(&untagged, magenta_cmyk_tiff(None)).unwrap();
    // A CMYK profile header with nothing a transform can be read from.
    let mut broken = vec![0u8; 400];
    broken[..4].copy_from_slice(&400u32.to_be_bytes());
    broken[12..16].copy_from_slice(b"prtr");
    broken[16..20].copy_from_slice(b"CMYK");
    broken[20..24].copy_from_slice(b"Lab ");
    broken[36..40].copy_from_slice(b"acsp");
    std::fs::write(&unusable, magenta_cmyk_tiff(Some(&broken))).unwrap();
    let magenta = [0.0, 1.0, 0.0, 0.0];
    let rgb8 = |c: [f32; 3]| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
    let working = cms::working();
    let (own, plain) = (rgb8(working.with_cmyk_icc(&icc).unwrap().cmyk_to_srgb(magenta, false)), rgb8(working.cmyk_to_srgb(magenta, false)));
    assert!(own.iter().zip(plain).any(|(a, b)| (a - b).abs() > 10), "the profiles differ: {own:?} vs {plain:?}");
    let open = |path: &std::path::Path, policy: &str| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": policy}));
        let r = exec(&mut s, "document.open", json!({"path": path.to_str().unwrap()}));
        (r, s)
    };
    let embedded = |s: &Session| image_nodes(s).iter().map(|n| n.extras().embedded_profile).collect::<Vec<_>>();
    let shown = |s: &Session| middle_color(&mut Renderer::new(), &s.doc().unwrap().doc);

    let (_, mut kept) = open(&tagged, "preserveEmbedded");
    assert_eq!(embedded(&kept), [true]);
    assert!(near_rgb(shown(&kept), own), "{:?} vs {own:?}", shown(&kept));
    assert_eq!(doc_profiles(&kept.doc().unwrap().doc), (None, None), "the document is not assigned the profile");
    {
        let d = &kept.doc().unwrap().doc;
        let blob = d.images.values().next().unwrap();
        assert_eq!(blob.bytes.as_slice(), std::fs::read(&tagged).unwrap().as_slice(), "the file's bytes");
        assert_eq!(blob.cmyk_icc_profile().as_deref(), Some(&icc[..]));
        assert!(blob.cmyk().unwrap().data.chunks(4).all(|p| p == [0, 255, 0, 0]), "the inks as they are");
    }

    for (path, policy) in [(&tagged, "preserveNumbers"), (&tagged, "off"), (&untagged, "preserveEmbedded")] {
        let (_, s) = open(path, policy);
        assert_eq!(embedded(&s), [false], "{path:?} {policy}");
        assert!(near_rgb(shown(&s), plain), "{path:?} {policy}: {:?} vs {plain:?}", shown(&s));
    }
    let (r, s) = open(&unusable, "preserveEmbedded");
    assert_eq!(embedded(&s), [false]);
    assert!(near_rgb(shown(&s), plain), "{:?} vs {plain:?}", shown(&s));
    let warned = r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("CMYK profile the image embeds"));
    assert!(warned, "{r}");

    // New from Template reads the file as opening does.
    let mut from_template = session();
    exec(&mut from_template, "edit.colorSettings", json!({"cmykPolicy": "preserveEmbedded"}));
    exec(&mut from_template, "file.newFromTemplate", json!({"path": tagged.to_str().unwrap()}));
    assert_eq!(embedded(&from_template), [true]);

    // Saved and opened again under another policy, and copied and pasted.
    exec(&mut kept, "file.saveAs", json!({"path": saved.to_str().unwrap()}));
    let (_, mut reopened) = open(&saved, "preserveNumbers");
    assert_eq!(embedded(&reopened), [true]);
    assert!(near_rgb(shown(&reopened), own), "{:?} vs {own:?}", shown(&reopened));
    assert_eq!(
        reopened.doc().unwrap().doc.images.values().next().unwrap().bytes.as_slice(),
        std::fs::read(&tagged).unwrap().as_slice(),
        "the file's bytes, saved"
    );
    let id = image_nodes(&reopened)[0].id;
    select(&mut reopened, &[id]);
    exec(&mut reopened, "edit.copy", json!({}));
    exec(&mut reopened, "edit.paste", json!({}));
    assert_eq!(embedded(&reopened), [true, true], "copied with the image");

    // One image shown both ways, by renderers that drew the other way first.
    let flagged = kept.doc().unwrap().doc.as_ref().clone();
    let mut unflagged = flagged.clone();
    unflagged.edit_nodes_where(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)), |n| n.extras_mut().embedded_profile = false);
    let mut r = Renderer::new();
    assert!(near_rgb(middle_color(&mut r, &flagged), own));
    assert!(near_rgb(middle_color(&mut r, &unflagged), plain), "{:?} vs {plain:?}", middle_color(&mut r, &unflagged));
    let mut r = Renderer::new();
    assert!(near_rgb(middle_color(&mut r, &unflagged), plain));
    assert!(near_rgb(middle_color(&mut r, &flagged), own), "{:?} vs {own:?}", middle_color(&mut r, &flagged));
    // Shrunk through the image's mips, made and then kept.
    let mips = RenderOptions { image_mips: true, ..Default::default() };
    let quarter = |r: &mut Renderer, d: &vectorcraft_doc::Document| {
        let px = r.render(d, 4, 4, Affine::scale(0.25), &mips).pixels;
        let at = (2 * 4 + 2) * 4;
        [px[at], px[at + 1], px[at + 2]].map(i32::from)
    };
    for _ in 0..2 {
        assert!(near_rgb(quarter(&mut r, &flagged), own), "{:?} vs {own:?}", quarter(&mut r, &flagged));
        assert!(near_rgb(quarter(&mut r, &unflagged), plain), "{:?} vs {plain:?}", quarter(&mut r, &unflagged));
    }

    // Another working CMYK profile changes the image shown through it only.
    cms::set_active(&cms::ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..cms::working_settings() }).unwrap();
    let other = rgb8(cms::working().cmyk_to_srgb(magenta, false));
    assert!(other.iter().zip(plain).any(|(a, b)| (a - b).abs() > 3), "the working profiles differ: {other:?} vs {plain:?}");
    let own_now = rgb8(cms::working().with_cmyk_icc(&icc).unwrap().cmyk_to_srgb(magenta, false));
    assert!(near_rgb(middle_color(&mut r, &unflagged), other), "{:?} vs {other:?}", middle_color(&mut r, &unflagged));
    assert!(near_rgb(middle_color(&mut r, &flagged), own_now), "{:?} vs {own_now:?}", middle_color(&mut r, &flagged));
}

/// The image of [`magenta_cmyk_tiff`] with the ICC profile `icc` as a TIFF, a JPEG and a PSD file,
/// each with its file name.
#[allow(clippy::unwrap_used, reason = "a test helper: a JPEG that can't be written fails the test")]
fn magenta_cmyk_files(icc: &[u8]) -> [(&'static str, Vec<u8>); 3] {
    use vectorcraft_render::encode::jpeg::{ColorModel, JpegOptions, encode};
    let options = JpegOptions { color_model: ColorModel::Cmyk, embed_icc: false, ..Default::default() };
    let jpeg = encode(&[0, 255, 0, 0].repeat(256), 16, 16, 100, None, &options).unwrap();
    let mut resource = [b"8BIM".as_slice(), &1039u16.to_be_bytes(), &[0; 2], &u32::try_from(icc.len()).unwrap().to_be_bytes(), icc].concat();
    resource.resize(resource.len().next_multiple_of(2), 0);
    // One layer record would be read as a layer; this file has its merged image only, stored raw
    // with 255 for no ink.
    let psd = [
        b"8BPS\0\x01\0\0\0\0\0\0\0\x04".as_slice(),
        &16u32.to_be_bytes(),
        &16u32.to_be_bytes(),
        &[0, 8, 0, 4, 0, 0, 0, 0],
        &u32::try_from(resource.len()).unwrap().to_be_bytes(),
        &resource,
        &[0; 4],
        &[0; 2],
        &[255; 256],
        &[0; 256],
        &[255; 512],
    ]
    .concat();
    [("magenta.tif", magenta_cmyk_tiff(Some(icc))), ("magenta.jpg", vectorcraft_doc::cmyk::jpeg_with_icc(&jpeg, icc).unwrap()), ("magenta.psd", psd)]
}

/// Whether each image of the document in front shows its inks through its own profile.
fn shown_through_own(s: &Session) -> Vec<bool> {
    image_nodes(s).iter().map(|n| n.extras().embedded_profile).collect()
}

/// The color the middle of the one 16 × 16 pixel image of the document in front draws in.
#[allow(clippy::unwrap_used, reason = "a test helper: a session without a document fails the test")]
fn drawn_image(s: &Session) -> [i32; 3] {
    let nodes = image_nodes(s);
    assert_eq!(nodes.len(), 1, "one image object");
    let to_pixels = match &nodes[0].kind {
        vectorcraft_doc::NodeKind::Image(im) => im.xf.inverse(),
        _ => Affine::IDENTITY,
    };
    let px = Renderer::new().render(&s.doc().unwrap().doc, 16, 16, to_pixels, &RenderOptions::default()).pixels;
    let at = (8 * 16 + 8) * 4;
    [px[at], px[at + 1], px[at + 2]].map(i32::from)
}

/// The CMYK policy decides which profile a CMYK image's inks show through whatever format its file
/// has and however an RGB document takes it in: opened, as a template, placed embedded and placed
/// linked. Preserve Embedded Profiles shows them through the file's profile and Preserve Numbers
/// through the working one.
#[test]
fn cmyk_images_of_every_format_show_through_the_profile_the_policy_keeps() {
    if !in_own_process("color_settings::cmyk_images_of_every_format_show_through_the_profile_the_policy_keeps") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("embedded-cmyk-formats");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let magenta = [0.0, 1.0, 0.0, 0.0];
    let rgb8 = |c: [f32; 3]| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
    let working = cms::working();
    let (own, plain) = (rgb8(working.with_cmyk_icc(&icc).unwrap().cmyk_to_srgb(magenta, false)), rgb8(working.cmyk_to_srgb(magenta, false)));
    assert!(own.iter().zip(plain).any(|(a, b)| (a - b).abs() > 10), "the profiles differ: {own:?} vs {plain:?}");
    for (name, bytes) in magenta_cmyk_files(&icc) {
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let path = path.to_str().unwrap();
        for (policy, through_own, color) in [("preserveEmbedded", true, own), ("preserveNumbers", false, plain)] {
            for (command, p) in [
                ("document.open", json!({"path": path})),
                ("file.newFromTemplate", json!({"path": path})),
                ("file.place", json!({"path": path, "link": false})),
                ("file.place", json!({"path": path, "link": true})),
            ] {
                let mut s = session();
                exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": policy}));
                exec(&mut s, command, p.clone());
                assert_eq!(shown_through_own(&s), [through_own], "{command} {p}, {policy}");
                let got = drawn_image(&s);
                assert!(near_rgb(got, color), "{command} {p}, {policy}: {got:?}, not {color:?}");
            }
        }
    }
}

/// An image whose profile can't convert shows its inks through the document's CMYK profile under
/// Preserve Embedded Profiles, and each command that takes it in says so once. Embedding it with a
/// policy that leaves profiles alone says nothing.
#[test]
fn a_cmyk_profile_that_cant_show_the_inks_is_reported_once() {
    if !in_own_process("color_settings::a_cmyk_profile_that_cant_show_the_inks_is_reported_once") {
        return;
    }
    const SHOWN: &str = "so its inks show through the document's CMYK profile";
    // The PSD reader's note about a profile it can't read stands in for the one above.
    const UNREAD: &str = "the profile the file embeds can't be used for its CMYK colors (";
    let _g = settings();
    let dir = fresh_dir("unusable-cmyk-formats");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let said = |r: &serde_json::Value| {
        let warnings = r.get("warnings").and_then(|w| w.as_array()).cloned().unwrap_or_default();
        let says = |w: &str| w.contains(SHOWN) || w.contains(UNREAD);
        warnings.iter().filter(|w| says(w.as_str().unwrap())).count()
    };
    for (name, bytes) in magenta_cmyk_files(&broken_cmyk_icc()) {
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let path = path.to_str().unwrap();
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "preserveEmbedded"}));
        for link in [false, true] {
            let r = exec(&mut s, "file.place", json!({"path": path, "link": link}));
            assert_eq!(said(&r), 1, "{name}, link {link}: {r}");
        }
        let ids: Vec<u64> = image_nodes(&s).iter().map(|n| n.id.0).collect();
        let r = exec(&mut s, "links.replaceEmbedded", json!({"ids": ids, "dataBase64": b64(&bytes)}));
        assert_eq!(said(&r), 1, "{name}, replaced: {r}");
        let r = exec(&mut s, "links.relink", json!({"ids": ids, "path": path}));
        assert_eq!(said(&r), 1, "{name}, relinked: {r}");
        let r = exec(&mut s, "links.embed", json!({"ids": ids}));
        assert_eq!(said(&r), 1, "{name}, embedded: {r}");
        // A data set's file, shown by both images.
        exec(&mut s, "variable.define", json!({"name": "Photo", "kind": "image"}));
        exec(&mut s, "variable.bind", json!({"variable": "Photo", "ids": ids}));
        exec(&mut s, "dataset.new", json!({"name": "Row", "values": {"Photo": path}}));
        let r = exec(&mut s, "dataset.select", json!({"name": "Row"}));
        assert_eq!((&r["applied"], said(&r)), (&json!(2), 1), "{name}, from a data set: {r}");
        assert!(r["warnings"][0].as_str().unwrap().starts_with(name), "{r}");
        assert_eq!(shown_through_own(&s), [false; 2], "{name}");

        exec(&mut s, "links.relink", json!({"ids": ids, "path": path}));
        exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "off"}));
        let r = exec(&mut s, "links.embed", json!({"ids": ids}));
        assert_eq!(said(&r), 0, "{name}, embedded with the policy off: {r}");
    }
}

/// Two files of one name in different folders, each with a profile that can't convert: a data set and
/// Relink warn of both, named by their paths, and once of a file that several objects show, also through
/// another spelling of its path and another name of it (a hard link).
#[test]
fn unusable_cmyk_profiles_of_files_of_one_name_are_reported_for_each_file() {
    if !in_own_process("color_settings::unusable_cmyk_profiles_of_files_of_one_name_are_reported_for_each_file") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("unusable-cmyk-names");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let bytes = magenta_cmyk_tiff(Some(&broken_cmyk_icc()));
    let paths = ["a", "b"].map(|folder| {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        let path = dir.join(folder).join("photo.tif");
        std::fs::write(&path, &bytes).unwrap();
        path.to_str().unwrap().to_owned()
    });
    // The second file, spelled otherwise.
    let again = dir.join("a").join("..").join("b").join("photo.tif").to_str().unwrap().to_owned();
    let alias = dir.join("b").join("alias.tif").to_str().unwrap().to_owned();
    std::fs::hard_link(&paths[1], &alias).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "preserveEmbedded"}));
    for _ in 0..4 {
        exec(&mut s, "file.place", json!({"name": "photo.tif", "dataBase64": b64(&bytes)}));
    }
    let ids: Vec<u64> = image_nodes(&s).iter().map(|n| n.id.0).collect();
    let files = [&paths[0], &paths[1], &again, &alias];
    let mut values = serde_json::Map::new();
    for ((id, path), name) in ids.iter().zip(files).zip(["One", "Two", "Three", "Four"]) {
        exec(&mut s, "variable.define", json!({"name": name, "kind": "image"}));
        exec(&mut s, "variable.bind", json!({"variable": name, "ids": [id]}));
        values.insert(name.into(), json!(path));
    }
    exec(&mut s, "dataset.new", json!({"name": "Row", "values": values}));
    let picks: Vec<_> = ids.iter().zip(files).map(|(id, path)| json!({"ids": [id], "path": path})).collect();
    for (command, p) in [("dataset.select", json!({"name": "Row"})), ("links.relink", json!({"scope": "each", "paths": picks}))] {
        let r = exec(&mut s, command, p);
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 2, "{command}: {r}");
        for (warning, path) in warnings.iter().zip(&paths) {
            assert!(warning.as_str().unwrap().starts_with(&format!("{path}: ")), "{command}: {r}");
        }
    }
}

/// An image object that is given other pixels shows them as the policy says then: Replace Image,
/// Relink, a data set's image and Embed Image. Update Links reads the same file again and keeps the
/// choice the object has.
#[test]
fn a_replaced_cmyk_image_shows_through_the_profile_the_policy_keeps() {
    if !in_own_process("color_settings::a_replaced_cmyk_image_shows_through_the_profile_the_policy_keeps") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("embedded-cmyk-replaced");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let [_, (_, tagged), _] = magenta_cmyk_files(&icc);
    let untagged = magenta_cmyk_tiff(None);
    let (tagged_path, untagged_path) = (dir.join("tagged.jpg"), dir.join("untagged.tif"));
    std::fs::write(&tagged_path, &tagged).unwrap();
    std::fs::write(&untagged_path, &untagged).unwrap();
    let (tagged_path, untagged_path) = (tagged_path.to_str().unwrap(), untagged_path.to_str().unwrap());
    let policy = |s: &mut Session, policy: &str| drop(exec(s, "edit.colorSettings", json!({"cmykPolicy": policy})));
    let mut s = session();
    policy(&mut s, "preserveEmbedded");
    exec(&mut s, "file.place", json!({"path": untagged_path, "link": false}));
    let id = image_nodes(&s)[0].id.0;
    assert_eq!(shown_through_own(&s), [false], "it has no profile");

    exec(&mut s, "links.replaceEmbedded", json!({"ids": [id], "dataBase64": b64(&tagged)}));
    assert_eq!(shown_through_own(&s), [true], "replaced with a tagged image");
    exec(&mut s, "links.replaceEmbedded", json!({"ids": [id], "dataBase64": b64(&untagged)}));
    assert_eq!(shown_through_own(&s), [false], "replaced with an untagged image");

    exec(&mut s, "links.relink", json!({"ids": [id], "path": tagged_path}));
    assert_eq!(shown_through_own(&s), [true], "relinked to a tagged file");
    exec(&mut s, "links.relink", json!({"ids": [id], "path": untagged_path}));
    assert_eq!(shown_through_own(&s), [false], "relinked to an untagged file");

    exec(&mut s, "variable.define", json!({"name": "Photo", "kind": "image"}));
    exec(&mut s, "variable.bind", json!({"variable": "Photo", "ids": [id]}));
    exec(&mut s, "dataset.new", json!({"name": "Tagged", "values": {"Photo": tagged_path}}));
    exec(&mut s, "dataset.select", json!({"name": "Tagged"}));
    assert_eq!(shown_through_own(&s), [true], "a data set's tagged file");

    // The file is read again under another policy, and then embedded under it.
    policy(&mut s, "preserveNumbers");
    let icc = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    std::fs::write(tagged_path, vectorcraft_doc::cmyk::jpeg_with_icc(&tagged, &icc).unwrap()).unwrap();
    assert_eq!(exec(&mut s, "links.update", json!({"ids": [id]}))["updated"], json!([id]));
    assert_eq!(only_image(&s).0.cmyk_icc_profile().as_deref(), Some(&*icc), "the file as it is now");
    assert_eq!(shown_through_own(&s), [true], "Update Links keeps the choice");
    exec(&mut s, "links.embed", json!({"ids": [id]}));
    assert_eq!(shown_through_own(&s), [false], "embedded with Preserve Numbers");

    // Linked under one policy, embedded under the other.
    exec(&mut s, "links.relink", json!({"ids": [id], "path": tagged_path}));
    assert_eq!(shown_through_own(&s), [false], "relinked with Preserve Numbers");
    policy(&mut s, "preserveEmbedded");
    exec(&mut s, "links.embed", json!({"ids": [id]}));
    assert_eq!(shown_through_own(&s), [true], "embedded with Preserve Embedded Profiles");
}

/// The preview kept of a linked CMYK image has the color its inks show in when the file is read:
/// through its own profile, or through the document's. Place, Relink under another policy, Update
/// Links, Unembed and opening the document make it so, and a document whose linked file is gone shows
/// that color.
#[test]
fn the_preview_of_a_linked_cmyk_image_shows_its_inks_through_the_chosen_profile() {
    if !in_own_process("color_settings::the_preview_of_a_linked_cmyk_image_shows_its_inks_through_the_chosen_profile") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("linked-cmyk-preview");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let magenta = [0.0, 1.0, 0.0, 0.0];
    let rgb8 = |c: [f32; 3]| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
    let working = cms::working();
    let (own, plain) = (rgb8(working.with_cmyk_icc(&icc).unwrap().cmyk_to_srgb(magenta, false)), rgb8(working.cmyk_to_srgb(magenta, false)));
    assert!(own.iter().zip(plain).any(|(a, b)| (a - b).abs() > 10), "the profiles differ: {own:?} vs {plain:?}");
    let policy = |s: &mut Session, policy: &str| drop(exec(s, "edit.colorSettings", json!({"cmykPolicy": policy})));
    let preview = |s: &Session| {
        let nodes = image_nodes(s);
        let vectorcraft_doc::NodeKind::Image(im) = &nodes[0].kind else { panic!("an image") };
        let png = s.doc().unwrap().doc.images[&im.key].proxy.clone().expect("a preview");
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (256, 256));
        img.get_pixel(128, 128).0.map(i32::from)
    };
    let path = dir.join("magenta.tif");
    let file = path.to_str().unwrap();
    for (before, after, first, second) in [("preserveEmbedded", "preserveNumbers", own, plain), ("preserveNumbers", "preserveEmbedded", plain, own)] {
        let document = dir.join(format!("{after}.vectorcraft"));
        let document = document.to_str().unwrap();
        std::fs::write(&path, cmyk_tiff(300, [0, 255, 0, 0], Some(&icc))).unwrap();
        let mut s = session();
        policy(&mut s, before);
        exec(&mut s, "file.place", json!({"path": file, "link": true}));
        assert!(near_rgb(preview(&s), first), "{before}: {:?}, not {first:?}", preview(&s));
        let id = image_nodes(&s)[0].id.0;

        // The same file, linked again as another policy has it.
        policy(&mut s, after);
        exec(&mut s, "links.relink", json!({"ids": [id], "path": file}));
        assert!(near_rgb(preview(&s), second), "relinked, {after}: {:?}, not {second:?}", preview(&s));

        // Update Links keeps the choice the object has, whatever the policy.
        policy(&mut s, before);
        std::fs::write(&path, cmyk_tiff(320, [0, 255, 0, 0], Some(&icc))).unwrap();
        assert_eq!(exec(&mut s, "links.update", json!({"ids": [id]}))["updated"], json!([id]));
        assert!(near_rgb(preview(&s), second), "updated, {after}: {:?}, not {second:?}", preview(&s));

        exec(&mut s, "file.saveAs", json!({"path": document}));
        let mut opened = session();
        exec(&mut opened, "document.open", json!({"path": document}));
        assert!(near_rgb(preview(&opened), second), "opened, {after}: {:?}, not {second:?}", preview(&opened));
        std::fs::remove_file(&path).unwrap();
        let mut missing = session();
        exec(&mut missing, "document.open", json!({"path": document}));
        assert!(near_rgb(drawn_image(&missing), second), "without its file, {after}: {:?}, not {second:?}", drawn_image(&missing));

        // Embedded as the first policy has it, then written to a file and linked to it.
        exec(&mut s, "links.embed", json!({"ids": [id]}));
        let unembedded = dir.join(format!("{before}.tif"));
        exec(&mut s, "links.unembed", json!({"id": id, "path": unembedded.to_str().unwrap()}));
        assert!(near_rgb(preview(&s), first), "unembedded, {before}: {:?}, not {first:?}", preview(&s));
    }
}

/// Update Links warns once of a file whose new CMYK profile can't show the inks when any image it
/// reads again shows through that profile: the second of two objects, or one in a symbol that shows
/// the content of the object updated. Images shown through the document's profile have no warning.
#[test]
fn updating_a_link_reports_a_cmyk_profile_that_cant_show_the_inks_any_more() {
    if !in_own_process("color_settings::updating_a_link_reports_a_cmyk_profile_that_cant_show_the_inks_any_more") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("unusable-cmyk-update");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let path = dir.join("magenta.tif");
    for (own, symbol) in [(false, false), (true, false), (true, true)] {
        std::fs::write(&path, cmyk_tiff(16, [0, 255, 0, 0], Some(&icc))).unwrap();
        let mut s = session();
        let place = |s: &mut Session| exec(s, "file.place", json!({"path": path.to_str().unwrap(), "link": true}))["ids"][0].as_u64().unwrap();
        exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "preserveNumbers"}));
        let first = place(&mut s);
        let policy = if own { "preserveEmbedded" } else { "preserveNumbers" };
        exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": policy}));
        let second = place(&mut s);
        let through_own = |id: u64| s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().extras().embedded_profile;
        assert_eq!([through_own(first), through_own(second)], [false, own]);
        assert_eq!(s.doc().unwrap().doc.images.len(), 1);
        let ids = if symbol {
            exec(&mut s, "symbol.new", json!({"name": "Linked Image", "ids": [second]}));
            vec![first]
        } else {
            vec![first, second]
        };

        std::fs::write(&path, cmyk_tiff(20, [0, 255, 0, 0], Some(&broken_cmyk_icc()))).unwrap();
        let r = exec(&mut s, "links.update", json!({"ids": ids}));
        assert_eq!(r["updated"], json!(ids), "{r}");
        let warnings = r["warnings"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(warnings.len(), usize::from(own), "{r}");
        assert!(warnings.iter().all(|w| w.as_str().unwrap().starts_with("magenta.tif: the CMYK profile the image embeds can't be used")), "{r}");
        let mut images = vec![];
        s.doc().unwrap().doc.visit_stored(|n, _| {
            if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
                images.push((im.width, n.extras().embedded_profile));
            }
        });
        images.sort_unstable();
        assert_eq!(images, [(20, false), (20, own)], "both read again, each with its choice");
    }
}

/// A recovered document that updates its links says that an image's CMYK profile can't be used any more.
#[test]
fn recovering_updates_a_link_and_reports_its_unusable_cmyk_profile() {
    if !in_own_process("color_settings::recovering_updates_a_link_and_reports_its_unusable_cmyk_profile") {
        return;
    }
    use vectorcraft_engine::cmd::recovery::MemoryStore;
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    // The folder is removed when `dir` is dropped.
    let dir = fresh_dir("unusable-cmyk-recovered");
    let image = dir.join("magenta.tif");
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    std::fs::write(&image, cmyk_tiff(300, [0, 255, 0, 0], Some(&icc))).unwrap();
    let store = std::sync::Arc::new(MemoryStore::default());
    let mut s = session();
    s.recovery.set_store(store.clone());
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "cmykPolicy": "preserveEmbedded"}));
    exec(&mut s, "file.place", json!({"path": image, "link": true}));
    assert_eq!(shown_through_own(&s), [true]);
    exec(&mut s, "file.recovery.save", json!({}));
    drop(s);
    std::fs::write(&image, cmyk_tiff(320, [0, 255, 0, 0], Some(&broken_cmyk_icc()))).unwrap();

    let mut s = session();
    s.recovery.set_store(store);
    exec(&mut s, "prefs.set", json!({"key": "updateLinks", "value": "automatically"}));
    let r = exec(&mut s, "file.recovery.restore", json!({}));
    let restored = &r["restored"][0];
    assert_eq!(restored["updatedLinks"][0]["name"], "magenta.tif", "{r}");
    let warnings = restored["warnings"].as_array().unwrap();
    let notes = warnings.iter().filter(|w| w.as_str().unwrap().starts_with("magenta.tif: the CMYK profile the image embeds can't be used"));
    assert_eq!(notes.count(), 1, "{r}");
}

/// Automatic link updates report an unusable CMYK profile once, even after a second read.
#[test]
fn opening_updates_a_link_and_reports_its_unusable_cmyk_profile() {
    if !in_own_process("color_settings::opening_updates_a_link_and_reports_its_unusable_cmyk_profile") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open};

    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("unusable-cmyk-open");
    let (image, document) = (dir.join("magenta.tif"), dir.join("linked.vectorcraft"));
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    std::fs::write(&image, cmyk_tiff(300, [0, 255, 0, 0], Some(&icc))).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "cmykPolicy": "preserveEmbedded"}));
    exec(&mut s, "file.place", json!({"path": image, "link": true}));
    assert_eq!(shown_through_own(&s), [true]);
    exec(&mut s, "file.saveAs", json!({"path": document}));
    std::fs::write(&image, cmyk_tiff(320, [0, 255, 0, 0], Some(&broken_cmyk_icc()))).unwrap();

    let mut opened = session();
    exec(&mut opened, "prefs.set", json!({"key": "updateLinks", "value": "automatically"}));
    let check = |r: serde_json::Value, count: usize| {
        assert_eq!(r["updatedLinks"][0]["name"], "magenta.tif", "{r}");
        let warnings = r["warnings"].as_array().unwrap();
        let notes = warnings.iter().filter(|w| w.as_str().unwrap().starts_with("magenta.tif: the CMYK profile the image embeds can't be used"));
        assert_eq!(notes.count(), count, "{r}");
    };
    check(exec(&mut opened, "document.open", json!({"path": document})), 1);
    check(exec(&mut opened, "document.open", json!({"path": document, "colorMode": "cmyk"})), 0);

    let bytes = std::fs::read(&document).unwrap();
    let read = read_for_open("linked.vectorcraft", &bytes, document.to_str().map(str::to_owned), &json!({}), true, false).unwrap();
    assert!(!read.read_left());
    exec(&mut opened, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
    assert!(read.read_left(), "the opaque image's preview needs the new CMYK profile");
    let r = open_read(&mut opened, read).unwrap();
    assert!(!r.to_string().contains("couldn't be converted again"), "{r}");
    check(r, 1);
    let d = &opened.doc().unwrap().doc;
    let nodes = image_nodes(&opened);
    let vectorcraft_doc::NodeKind::Image(im) = &nodes[0].kind else { panic!("an image") };
    let proxy = d.images[&im.key].proxy.as_ref().unwrap();
    let preview = image::load_from_memory(proxy).unwrap().to_rgb8();
    assert!(near_rgb(preview.get_pixel(128, 128).0.map(i32::from), [255, 0, 255]));
}

/// A prepared linked CMYK image uses the current document profile for its preview.
#[test]
fn a_linked_cmyk_image_read_ahead_uses_the_new_document_profile_for_its_preview() {
    if !in_own_process("color_settings::a_linked_cmyk_image_read_ahead_uses_the_new_document_profile_for_its_preview") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("prepared-cmyk-preview");
    let path = dir.join("magenta.tif");
    std::fs::write(&path, cmyk_tiff(300, [0, 255, 0, 0], None)).unwrap();
    let place = json!({"path": path, "link": true});
    let mut s = session();
    exec(
        &mut s,
        "edit.colorSettings",
        json!({
            "cmyk": cms::GENERIC_CMYK, "rgbPolicy": "preserveEmbedded", "cmykPolicy": "preserveEmbedded"
        }),
    );
    let read = s.prepare_place(&place).unwrap().read().unwrap();
    let preview = |s: &Session| s.doc().unwrap().doc.images.values().next().unwrap().proxy.clone().unwrap();
    let mut reference = session();
    exec(&mut reference, "file.place", place.clone());
    let before = preview(&reference);
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::FOGRA52_CMYK}));
    let mut reference = session();
    exec(&mut reference, "edit.assignProfile", json!({"cmyk": cms::FOGRA52_CMYK}));
    exec(&mut reference, "file.place", place);
    let after = preview(&reference);
    assert_ne!(before, after);

    std::fs::remove_file(&path).unwrap();
    s.place_read(read).unwrap();
    assert_eq!(preview(&s), after);
}

/// A prepared linked CMYK preview uses the current black-point compensation.
#[test]
fn a_linked_cmyk_image_read_ahead_uses_the_new_black_point_compensation() {
    if !in_own_process("color_settings::a_linked_cmyk_image_read_ahead_uses_the_new_black_point_compensation") {
        return;
    }
    let _g = restored_settings();
    let dir = fresh_dir("prepared-cmyk-preview-bpc");
    let path = dir.join("black.tif");
    let place = json!({"path": path, "link": true});
    let preview = |s: &Session| s.doc().unwrap().doc.images.values().next().unwrap().proxy.clone().unwrap();
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    for (cmyk, embedded) in [(cms::GENERIC_CMYK, None), (cms::DEVICE_CMYK, Some(&icc[..]))] {
        std::fs::write(&path, cmyk_tiff(300, [0, 0, 0, 255], embedded)).unwrap();
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmyk": cmyk, "rgbPolicy": "preserveEmbedded", "cmykPolicy": "preserveEmbedded", "bpc": false}));
        let read = s.prepare_place(&place).unwrap().read().unwrap();
        let mut reference = session();
        exec(&mut reference, "file.place", place.clone());
        let before = preview(&reference);
        exec(&mut s, "edit.colorSettings", json!({"bpc": true}));
        let mut reference = session();
        exec(&mut reference, "file.place", place.clone());
        let after = preview(&reference);
        assert_ne!(before, after, "{cmyk}");

        std::fs::remove_file(&path).unwrap();
        s.place_read(read).unwrap();
        assert_eq!(preview(&s), after, "{cmyk}");
    }
}

/// Embedding a file from its saved preview keeps the preview of another link to the same image.
#[test]
fn embedding_a_file_keeps_the_preview_shared_with_another_link() {
    if !in_own_process("color_settings::embedding_a_file_keeps_the_preview_shared_with_another_link") {
        return;
    }
    let _g = restored_settings();
    let dir = fresh_dir("shared-cmyk-preview-embed");
    let (one, two, document) = (dir.join("one.tif"), dir.join("two.tif"), dir.join("linked.vectorcraft"));
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let bytes = cmyk_tiff(300, [0, 255, 0, 0], Some(&icc));
    let mut placed = session();
    exec(&mut placed, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "cmykPolicy": "preserveEmbedded"}));
    let place = |s: &mut Session, path: &std::path::Path| {
        std::fs::write(path, &bytes).unwrap();
        exec(s, "file.place", json!({"path": path, "link": true}))["ids"][0].as_u64().unwrap()
    };
    let first = place(&mut placed, &one);
    let second = place(&mut placed, &two);
    assert_eq!(placed.doc().unwrap().doc.images.len(), 1);
    exec(&mut placed, "file.saveAs", json!({"path": document}));
    for path in [&one, &two] {
        std::fs::remove_file(path).unwrap();
    }

    let mut s = session();
    exec(&mut s, "document.open", json!({"path": document}));
    let linked_blob = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let vectorcraft_doc::NodeKind::Image(im) = &d.node(vectorcraft_doc::NodeId(second)).unwrap().kind else { panic!("an image") };
        assert!(im.link.is_some());
        d.images[&im.key].clone()
    };
    let saved = linked_blob(&s);
    assert!(saved.is_proxy());
    std::fs::write(&one, bytes).unwrap();
    assert_eq!(exec(&mut s, "links.embed", json!({"ids": [first]}))["embedded"], json!([first]));
    let kept = linked_blob(&s);
    assert!(!kept.is_proxy());
    assert_eq!(kept.proxy, saved.proxy);
}

/// Embed Image names each linked file whose CMYK profile can't show the inks, also when the files
/// hold the same image, whether they were read before the command, by it or when they were placed.
#[test]
fn embedding_files_with_unusable_cmyk_profiles_names_each_file() {
    if !in_own_process("color_settings::embedding_files_with_unusable_cmyk_profiles_names_each_file") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("unusable-cmyk-embed");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let document = dir.join("linked.vectorcraft");
    let document = document.to_str().unwrap();
    let paths = ["one.tif", "two.tif"].map(|name| dir.join(name));
    // Larger than a preview, so that the document saves one.
    let bytes = cmyk_tiff(300, [0, 255, 0, 0], Some(&broken_cmyk_icc()));
    let write_files = || paths.iter().for_each(|path| std::fs::write(path, &bytes).unwrap());
    write_files();
    let mut placed = session();
    exec(&mut placed, "edit.colorSettings", json!({"cmykPolicy": "preserveEmbedded"}));
    for path in &paths {
        exec(&mut placed, "file.place", json!({"path": path.to_str().unwrap(), "link": true}));
    }
    assert_eq!(placed.doc().unwrap().doc.images.len(), 1, "both files are stored as one image");
    exec(&mut placed, "file.saveAs", json!({"path": document}));
    let embed = |s: &mut Session, ahead: bool, what: &str| {
        let of = json!({"ids": image_nodes(s).iter().map(|n| n.id.0).collect::<Vec<_>>()});
        if ahead {
            let read = s.prepare_embed(&of).unwrap().read().unwrap();
            s.hand_in_embed(Some(read));
        }
        let r = exec(s, "links.embed", of);
        assert_eq!(r["embedded"].as_array().unwrap().len(), 2, "{what}: {r}");
        let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap()).collect();
        assert_eq!(warnings.len(), 2, "{what}: {warnings:?}");
        for name in ["one.tif: ", "two.tif: "] {
            assert!(warnings.iter().any(|w| w.starts_with(name)), "{what}: {warnings:?}");
        }
    };
    for policy in ["preserveEmbedded", "convert"] {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert", "cmykPolicy": policy}));
        exec(&mut s, "document.open", json!({"path": document}));
        embed(&mut s, false, policy);
        for ahead in [false, true] {
            // Opened without its files, the document shows their preview.
            paths.iter().for_each(|path| std::fs::remove_file(path).unwrap());
            let mut s = session();
            exec(&mut s, "document.open", json!({"path": document}));
            write_files();
            embed(&mut s, ahead, if ahead { "read ahead" } else { "read by the command" });
        }
    }
}

/// The policy in force when an image is placed or pasted decides which profile its inks show
/// through, not the one in force when its file was read or copied.
#[test]
fn a_cmyk_image_read_ahead_shows_through_the_profile_the_policy_keeps_when_it_is_placed() {
    if !in_own_process("color_settings::a_cmyk_image_read_ahead_shows_through_the_profile_the_policy_keeps_when_it_is_placed") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let [_, (name, jpeg), _] = magenta_cmyk_files(&cms::icc_bytes(cms::FOGRA52_CMYK).unwrap());
    let data = b64(&jpeg);
    for (before, after, through_own) in [
        ("preserveEmbedded", "preserveNumbers", false),
        ("preserveNumbers", "preserveEmbedded", true),
        ("preserveEmbedded", "preserveEmbedded", true),
    ] {
        for paste in [false, true] {
            let what = format!("{before} then {after}, paste {paste}");
            let mut s = session();
            exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": before}));
            let read = if paste {
                exec(&mut s, "clipboard.importImage", json!({"dataBase64": data}));
                None
            } else {
                Some(s.prepare_place(&json!({"name": name, "dataBase64": data})).unwrap().read().unwrap())
            };
            exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": after}));
            match read {
                Some(read) => drop(s.place_read(read).unwrap()),
                None => drop(exec(&mut s, "edit.paste", json!({}))),
            }
            assert_eq!(shown_through_own(&s), [through_own], "{what}");
        }
    }
}

/// A CMYK document shows every image's inks through its own profile, so an image it takes in under
/// Preserve Embedded Profiles gets no choice of its own, which would change its colors when the
/// document becomes RGB, and no warning when its profile can't convert.
#[test]
fn an_image_taken_into_a_cmyk_document_keeps_showing_through_the_documents_profile() {
    if !in_own_process("color_settings::an_image_taken_into_a_cmyk_document_keeps_showing_through_the_documents_profile") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    for icc in [cms::icc_bytes(cms::FOGRA52_CMYK).unwrap().to_vec(), broken_cmyk_icc()] {
        let [_, (name, jpeg), _] = magenta_cmyk_files(&icc);
        let data = b64(&jpeg);
        for paste in [false, true] {
            let what = format!("profile of {} bytes, paste {paste}", icc.len());
            let mut s = session();
            exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "preserveEmbedded"}));
            if paste {
                // Copied while the document is still RGB.
                exec(&mut s, "clipboard.importImage", json!({"dataBase64": data}));
            }
            exec(&mut s, "file.documentColorMode", json!({"mode": "cmyk"}));
            let r = if paste { exec(&mut s, "edit.paste", json!({})) } else { exec(&mut s, "file.place", json!({"name": name, "dataBase64": data})) };
            assert!(!r.to_string().contains("so its inks show through"), "{what}: {r}");
            assert_eq!(shown_through_own(&s), [false], "{what}");
            exec(&mut s, "file.documentColorMode", json!({"mode": "rgb"}));
            assert_eq!(shown_through_own(&s), [false], "{what}, in RGB");
        }
    }
}

/// An image file opened in CMYK mode is an image in a CMYK document, so opening it chooses no
/// profile and warns of none, also when Color Settings change after the file is read.
#[test]
fn a_cmyk_image_opened_in_cmyk_mode_keeps_showing_through_the_documents_profile() {
    if !in_own_process("color_settings::a_cmyk_image_opened_in_cmyk_mode_keeps_showing_through_the_documents_profile") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open};
    let _g = settings();
    let dir = fresh_dir("embedded-cmyk-opened-in-cmyk");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    for icc in [cms::icc_bytes(cms::FOGRA52_CMYK).unwrap().to_vec(), broken_cmyk_icc()] {
        for (name, bytes) in magenta_cmyk_files(&icc) {
            let what = format!("{name}, profile of {} bytes", icc.len());
            let path = dir.join(name);
            std::fs::write(&path, &bytes).unwrap();
            let path = path.to_str().unwrap();
            let mut s = session();
            exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "preserveEmbedded"}));
            let r = exec(&mut s, "document.open", json!({"path": path, "colorMode": "cmyk"}));
            assert_eq!(s.doc().unwrap().doc.color_mode, vectorcraft_doc::ColorMode::Cmyk, "{what}");
            assert!(!r.to_string().contains("so its inks show through"), "{what}: {r}");
            assert_eq!(shown_through_own(&s), [false], "{what}");
            exec(&mut s, "file.documentColorMode", json!({"mode": "rgb"}));
            assert_eq!(shown_through_own(&s), [false], "{what}, in RGB");

            // Read under one policy and opened under the other.
            exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "preserveNumbers"}));
            let read = read_for_open(path, &bytes, Some(path.into()), &json!({"colorMode": "cmyk"}), false, false).unwrap();
            exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "preserveEmbedded"}));
            assert!(read.read_left(), "{what}: its images are taken in again");
            let r = open_read(&mut s, read).unwrap();
            assert!(!r.to_string().contains("so its inks show through"), "{what}, read ahead: {r}");
            assert_eq!(shown_through_own(&s), [false], "{what}, read ahead");
        }
    }
}

/// `img` as a PNG with the ICC profile `icc`.
#[allow(clippy::unwrap_used, reason = "a test helper: a PNG that can't be written fails the test")]
fn tagged_png(img: &image::DynamicImage, icc: &[u8]) -> Vec<u8> {
    use image::ImageEncoder as _;
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder.set_icc_profile(icc.to_vec()).unwrap();
    img.write_with_encoder(encoder).unwrap();
    png
}

/// The green the RGB images of the policy tests are filled with, and those images' side: more
/// pixels than one converted run holds.
const GREEN: [u8; 3] = [100, 160, 100];
const GREEN_SIDE: u32 = 80;

/// A PNG of [`GREEN`] with the ICC profile `icc`.
fn green_png(icc: &[u8]) -> Vec<u8> {
    tagged_png(&image::RgbImage::from_pixel(GREEN_SIDE, GREEN_SIDE, image::Rgb(GREEN)).into(), icc)
}

/// The pixels and ICC profile of the image the only image object of the document in front shows.
#[allow(clippy::unwrap_used, reason = "a test helper: a document without one readable image fails the test")]
fn only_image(s: &Session) -> (vectorcraft_doc::ImageBlob, image::DynamicImage, Option<Vec<u8>>) {
    let nodes = image_nodes(s);
    assert_eq!(nodes.len(), 1, "one image object");
    let key = match &nodes[0].kind {
        vectorcraft_doc::NodeKind::Image(im) => Some(im.key.as_str()),
        _ => None,
    };
    let blob = s.doc().unwrap().doc.images[key.unwrap()].clone();
    let (pixels, icc) = vectorcraft_doc::decode::decode_within(&blob.bytes, vectorcraft_doc::MAX_RASTER_ALLOC).unwrap().unwrap();
    (blob, pixels, icc)
}

/// The first and last RGB pixels of `img`.
fn end_pixels(img: &image::DynamicImage) -> [[i32; 3]; 2] {
    let rgb = img.to_rgb8();
    let at = |x, y| rgb.get_pixel(x, y).0.map(i32::from);
    [at(0, 0), at(rgb.width() - 1, rgb.height() - 1)]
}

/// [`GREEN`] in the profile `icc`, converted through the color settings `cms`.
#[allow(clippy::unwrap_used, reason = "a test helper: a built-in profile that can't convert fails the test")]
fn green_through(icc: &[u8], cms: &cms::Cms) -> [i32; 3] {
    let own = cms::IccProfile::from_bytes(None, icc).unwrap();
    cms.tagged_to_rgb(&own, &GREEN.map(|v| f32::from(v) / 255.0)).unwrap().map(|v| (v * 255.0).round() as i32)
}

fn b64(bytes: &[u8]) -> String {
    vectorcraft_format::base64_encode(bytes)
}

/// Color Settings' RGB policy decides what an embedded image with another profile than the
/// document's becomes: Preserve Embedded Profiles keeps the file, Off keeps the numbers without the
/// profile, and Convert to Working Space keeps the look with the document's numbers.
#[test]
fn placing_an_rgb_image_embedded_follows_the_rgb_policy() {
    if !in_own_process("color_settings::placing_an_rgb_image_embedded_follows_the_rgb_policy") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let png = green_png(&icc);
    let (numbers, own) = (GREEN.map(i32::from), green_through(&icc, &cms::working()));
    assert!((numbers[0] - own[0]).abs() > 10, "the profiles differ: {own:?}");
    for (policy, stored, shown) in [("preserveEmbedded", numbers, own), ("off", numbers, numbers), ("convert", own, own)] {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": policy}));
        let r = exec(&mut s, "file.place", json!({"name": "green.png", "dataBase64": b64(&png), "rect": [0, 0, 16, 16]}));
        assert_eq!(r["warnings"], json!([]), "{policy}");
        let (blob, pixels, kept) = only_image(&s);
        assert_eq!(blob.bytes.as_slice() == png.as_slice(), policy == "preserveEmbedded", "{policy}: the file's bytes");
        assert_eq!(kept.is_some(), policy == "preserveEmbedded", "{policy}: the profile");
        for px in end_pixels(&pixels) {
            for (a, b) in px.iter().zip(stored) {
                assert!((a - b).abs() <= 1, "{policy}: {px:?}, not {stored:?}");
            }
        }
        let got = middle_color(&mut Renderer::new(), &s.doc().unwrap().doc);
        assert!(near_rgb(got, shown), "{policy}: shown as {got:?}, not {shown:?}");
    }
}

/// A 2 × 2 JPEG 2000 checker, red at its top left and white at its bottom right, that embeds an ICC
/// profile, and that profile: sRGB with its red and green primaries exchanged.
#[allow(clippy::unwrap_used, reason = "a test helper: a fixture without the boxes it needs fails the test")]
fn tagged_jpeg_2000() -> (Vec<u8>, Vec<u8>) {
    // sRGB with its red and green primaries exchanged.
    let mut icc = cms::icc_bytes(cms::SRGB).unwrap().to_vec();
    let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    for entry in icc[132..132 + tags * 12].as_chunks_mut::<12>().0 {
        match &entry[..4] {
            b"rXYZ" => entry[0] = b'g',
            b"gXYZ" => entry[0] = b'r',
            _ => {}
        }
    }
    // The profile goes in place of the 15-byte color box, the last one of the image header box.
    let mut file = include_bytes!("../fixtures/jpeg2000/checker.jp2").to_vec();
    let at = |name: &[u8]| file.windows(4).position(|w| w == name).unwrap() - 4;
    let (header, color) = (at(b"jp2h"), at(b"colr"));
    let size = |bytes: usize| u32::try_from(bytes).unwrap().to_be_bytes();
    let colr = [&size(11 + icc.len())[..], b"colr", &[2, 0, 0], &icc].concat();
    let header_size = size(color - header + colr.len());
    file.splice(color..color + 15, colr);
    file[header..header + 4].copy_from_slice(&header_size);
    (file, icc)
}

/// The RGB policy acts on the profile a JPEG 2000 image embeds as it does on a PNG's.
#[test]
fn placing_a_jpeg_2000_image_follows_the_rgb_policy() {
    if !in_own_process("color_settings::placing_a_jpeg_2000_image_follows_the_rgb_policy") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (file, icc) = tagged_jpeg_2000();
    let (red, green, white) = ([255, 0, 0], [0, 255, 0], [255; 3]);
    for (policy, first, profile) in [("preserveEmbedded", red, Some(&icc)), ("off", red, None), ("convert", green, None)] {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": policy}));
        let r = exec(&mut s, "file.place", json!({"name": "checker.jp2", "dataBase64": b64(&file)}));
        assert_eq!(r["warnings"], json!([]), "{policy}");
        let (_, pixels, kept) = only_image(&s);
        assert_eq!(kept.as_ref(), profile, "{policy}: the profile");
        let [start, end] = end_pixels(&pixels);
        assert!(near_rgb(start, first) && near_rgb(end, white), "{policy}: {start:?} and {end:?}");
    }
}

/// In a document whose RGB profile is not sRGB, Image Trace and Concept to Vector fill with the
/// document's numbers for the color a tagged image shows, one tagged sRGB included, and keep the
/// numbers of one in the document's own space.
#[test]
fn traced_art_shows_the_color_of_a_tagged_image() {
    if !in_own_process("color_settings::traced_art_shows_the_color_of_a_tagged_image") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let doc_cms = cms::for_document(Some(cms::DISPLAY_P3), None);
    for name in [cms::SRGB, cms::WIDE_GAMUT_RGB, cms::DISPLAY_P3] {
        let icc = cms::icc_bytes(name).unwrap();
        let want = if name == cms::DISPLAY_P3 {
            GREEN.map(i32::from)
        } else {
            let pixel = image::RgbImage::from_pixel(1, 1, image::Rgb(GREEN));
            let shown = vectorcraft_doc::source_icc::in_srgb(pixel.into(), Some(&icc)).to_rgb8().get_pixel(0, 0).0;
            let want = doc_cms.srgb_to_rgb(shown.map(|v| f32::from(v) / 255.0)).map(|v| (v * 255.0).round() as i32);
            assert!(!near_rgb(GREEN.map(i32::from), want), "{name}: the document's numbers differ: {want:?}");
            want
        };
        // The green over the whole image but a white strip at its right, so that there is an edge.
        let white_from = GREEN_SIDE - 16;
        let art = image::RgbImage::from_fn(GREEN_SIDE, GREEN_SIDE, |x, _| image::Rgb(if x < white_from { GREEN } else { [255; 3] }));
        let png = tagged_png(&art.into(), &icc);
        for command in ["trace", "concept"] {
            let mut s = session();
            exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
            exec(&mut s, "file.place", json!({"name": "green.png", "dataBase64": b64(&png)}));
            let id = image_nodes(&s)[0].id;
            select(&mut s, &[id]);
            if command == "trace" {
                exec(&mut s, "imageTrace.makeAndExpand", json!({"params": {"mode": "color", "palette": "limited", "colors": 2}}));
            } else {
                let job = exec(&mut s, "conceptVector.generate", json!({"provider": "offline.traceStyles", "styles": ["flatColor"]}))["job"].clone();
                exec(&mut s, "conceptVector.insert", json!({"job": job, "variations": ["flatColor"]}));
            }
            let mut fills = vec![];
            s.doc().unwrap().doc.walk(|n| {
                if let Some(Color::Rgb { r, g, b }) = n.appearance.fill().and_then(|f| f.paint.color()) {
                    fills.push([r, g, b].map(|v| (v * 255.0).round() as i32));
                }
            });
            assert!(fills.iter().any(|c| near_rgb(*c, want)), "{command}, {name}: {fills:?}, not {want:?}");
        }
    }
}

/// Image Trace with a library palette compares an image in the document's own RGB profile, which
/// keeps its numbers, with the swatches' numbers, not with the sRGB colors they show: the swatch that
/// shows as the numbers of the image's green does not take its place.
#[test]
fn a_library_palette_matches_the_numbers_of_an_image_in_the_documents_profile() {
    if !in_own_process("color_settings::a_library_palette_matches_the_numbers_of_an_image_in_the_documents_profile") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let doc_cms = cms::for_document(Some(cms::DISPLAY_P3), None);
    let [r, g, b] = doc_cms.srgb_to_rgb(GREEN.map(|v| f32::from(v) / 255.0));
    let (green, decoy) = (Color::rgb8(GREEN[0], GREEN[1], GREEN[2]), Color::rgb(r, g, b));
    assert!(!near_rgb(GREEN.map(i32::from), [r, g, b].map(|v| (v * 255.0).round() as i32)), "the swatches differ: {decoy:?}");
    let white_from = GREEN_SIDE - 16;
    let art = image::RgbImage::from_fn(GREEN_SIDE, GREEN_SIDE, |x, _| image::Rgb(if x < white_from { GREEN } else { [255; 3] }));
    let mut s = session();
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
    exec(&mut s, "file.place", json!({"name": "green.png", "dataBase64": b64(&tagged_png(&art.into(), &cms::icc_bytes(cms::DISPLAY_P3).unwrap()))}));
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.swatch_groups.clear();
        d.swatches.clear();
        for (name, color) in [("Decoy", decoy), ("Green", green), ("White", Color::rgb8(255, 255, 255))] {
            let paint = vectorcraft_color::Paint::solid(color);
            d.swatches.push(vectorcraft_color::Swatch { name: name.into(), paint, global: false, spot: false });
        }
    }
    let id = image_nodes(&s)[0].id;
    select(&mut s, &[id]);
    let params = json!({"mode": "color", "palette": "documentLibrary", "library": "document", "gradients": false});
    exec(&mut s, "imageTrace.makeAndExpand", json!({"params": params}));
    let mut fills = vec![];
    s.doc().unwrap().doc.walk(|n| fills.extend(n.appearance.fill().and_then(|f| f.paint.color())));
    assert!(fills.contains(&green), "{fills:?}");
    assert!(!fills.contains(&decoy), "{fills:?}");
}

/// Variations made in one RGB profile and inserted once the document has another, with the front
/// settings different while they were made, keep the color the image shows.
#[test]
fn inserted_variations_keep_their_colors_when_the_document_profile_changes() {
    if !in_own_process("color_settings::inserted_variations_keep_their_colors_when_the_document_profile_changes") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let p3 = cms::icc_bytes(cms::DISPLAY_P3).unwrap();
    let shown = cms::for_document(Some(cms::DISPLAY_P3), None).rgb_to_srgb(GREEN.map(|v| f32::from(v) / 255.0));
    let want = shown.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
    assert!(!near_rgb(GREEN.map(i32::from), want), "{want:?}");
    let white_from = GREEN_SIDE - 16;
    let art = image::RgbImage::from_fn(GREEN_SIDE, GREEN_SIDE, |x, _| image::Rgb(if x < white_from { GREEN } else { [255; 3] }));
    let mut s = session();
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
    exec(&mut s, "file.place", json!({"name": "green.png", "dataBase64": b64(&tagged_png(&art.into(), &p3))}));
    let id = image_nodes(&s)[0].id;
    select(&mut s, &[id]);
    let params = json!({"provider": "offline.traceStyles", "styles": ["flatColor"]});
    let run = vectorcraft_engine::cmd::conceptvector::ConceptRun::prepare(&s, &params).unwrap();
    // Another document's settings are active while the provider runs.
    let made = cms::with_active(cms::for_document(Some(cms::SRGB), None), || run.run(&|_, _| true)).unwrap();
    assert!(made.iter().any(|v| v.working_rgb), "read in the source document's own space");
    let job = run.finish(&mut s, made).unwrap()["job"].clone();
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::SRGB}));
    exec(&mut s, "conceptVector.insert", json!({"job": job, "variations": ["flatColor"]}));
    let mut fills = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let Some(Color::Rgb { r, g, b }) = n.appearance.fill().and_then(|f| f.paint.color()) {
            fills.push([r, g, b].map(|v| (v * 255.0).round() as i32));
        }
    });
    assert!(fills.iter().any(|c| near_rgb(*c, want)), "{fills:?}, not {want:?}");
}

/// In a document whose RGB profile is not sRGB a changed image carries that profile, and keeps its
/// 16 bits, its transparency and its resolution. An image already in that profile stays as it is.
#[test]
fn a_policy_brings_a_16_bit_image_into_the_documents_own_rgb_profile() {
    if !in_own_process("color_settings::a_policy_brings_a_16_bit_image_into_the_documents_own_rgb_profile") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (wide, p3) = (cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap(), cms::icc_bytes(cms::DISPLAY_P3).unwrap());
    let px = [25_700u16, 41_120, 25_700, 30_000];
    let img: image::DynamicImage = image::ImageBuffer::from_pixel(16, 16, image::Rgba(px)).into();
    let png = vectorcraft_doc::ppi::with_png_resolution(&tagged_png(&img, &wide), (144.0, 144.0));
    let place = |policy: &str, png: &[u8]| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": policy}));
        exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
        let r = exec(&mut s, "file.place", json!({"name": "wide.png", "dataBase64": b64(png)}));
        assert!(r["width"].as_f64().is_some_and(|w| (w - 8.0).abs() < 0.01), "{policy}: placed at 144 ppi: {r}");
        let (blob, pixels, icc) = only_image(&s);
        let ppi = vectorcraft_doc::ppi::resolution(&blob.bytes).unwrap();
        assert!((ppi.0 - 144.0).abs() < 0.1 && (ppi.1 - 144.0).abs() < 0.1, "{policy}: {ppi:?}");
        let image::DynamicImage::ImageRgba16(pixels) = pixels else { panic!("{policy}: not 16-bit RGBA") };
        (pixels.get_pixel(15, 15).0, icc, blob)
    };
    let (off, icc, _) = place("off", &png);
    assert_eq!(off, px, "the numbers");
    assert_eq!(icc.as_deref(), Some(&*p3), "read in the document's profile");
    let (converted, icc, _) = place("convert", &png);
    assert_eq!(icc.as_deref(), Some(&*p3));
    let own = cms::IccProfile::from_bytes(None, &wide).unwrap();
    let to = cms::for_document(Some(cms::DISPLAY_P3), None);
    let want = to.tagged_to_rgb(&own, &[px[0], px[1], px[2]].map(|v| f32::from(v) / 65_535.0)).unwrap();
    for (got, want) in converted.iter().zip(want) {
        assert!((f32::from(*got) / 65_535.0 - want).abs() < 0.002, "{converted:?}, not {want:?}");
    }
    assert!(converted[0].abs_diff(px[0]) > 500, "converted: {converted:?}");
    assert_eq!(converted[3], px[3], "the transparency");

    let in_p3 = vectorcraft_doc::ppi::with_png_resolution(&tagged_png(&img, &p3), (144.0, 144.0));
    for policy in ["off", "convert"] {
        let (_, _, blob) = place(policy, &in_p3);
        assert_eq!(blob.bytes.as_slice(), in_p3.as_slice(), "{policy}: the document's profile already");
    }
}

/// Off takes a JPEG's profile off without compressing it again, and leaves images without a
/// profile and gray ones as they are.
#[test]
fn the_off_policy_keeps_a_jpegs_compressed_pixels() {
    if !in_own_process("color_settings::the_off_policy_keeps_a_jpegs_compressed_pixels") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let mut plain = Vec::new();
    let img = image::RgbImage::from_fn(16, 16, |x, y| image::Rgb([x as u8 * 15, y as u8 * 15, 90]));
    img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut plain, 90)).unwrap();
    let tagged = vectorcraft_doc::cmyk::jpeg_with_icc(&plain, &icc).unwrap();
    let mut gray = Vec::new();
    image::GrayImage::from_pixel(16, 16, image::Luma([90])).write_with_encoder(image::codecs::png::PngEncoder::new(&mut gray)).unwrap();
    let place = |name: &str, bytes: &[u8]| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "off"}));
        exec(&mut s, "file.place", json!({"name": name, "dataBase64": b64(bytes)}));
        only_image(&s)
    };
    let (blob, pixels, icc) = place("photo.jpg", &tagged);
    assert_eq!((blob.mime.as_str(), icc), ("image/jpeg", None));
    let (before, _) = vectorcraft_doc::decode::decode_within(&tagged, vectorcraft_doc::MAX_RASTER_ALLOC).unwrap().unwrap();
    assert!(pixels == before, "the same pixels");
    assert!(blob.bytes.len() < tagged.len(), "the profile is gone");
    for (name, bytes) in [("plain.jpg", &plain), ("gray.png", &gray)] {
        assert!(place(name, bytes).0.bytes.as_slice() == bytes.as_slice(), "{name}");
    }
}

/// Color Settings' CMYK policy decides what an embedded CMYK image with another profile than the
/// document's becomes: Off and Preserve Numbers keep its inks without the profile, and Convert to
/// Working Space gives the inks that print its colors in the document's profile, in an image small
/// enough to convert color by color and in a larger one.
#[test]
fn placing_a_cmyk_image_embedded_follows_the_cmyk_policy() {
    if !in_own_process("color_settings::placing_a_cmyk_image_embedded_follows_the_cmyk_policy") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let inks = [0u8, 255, 0, 0];
    let own = std::sync::Arc::new(cms::IccProfile::from_bytes(None, &icc).unwrap());
    let place = |tiff: &[u8], policy: &str| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": policy}));
        let r = exec(&mut s, "file.place", json!({"name": "magenta.tif", "dataBase64": b64(tiff)}));
        let nodes = image_nodes(&s);
        assert_eq!(nodes.len(), 1, "{policy}");
        (r["warnings"].clone(), s.doc().unwrap().doc.images.values().next().unwrap().clone())
    };
    for side in [16, 300] {
        let tiff = cmyk_tiff(side, inks, Some(&icc));
        let (_, kept) = place(&tiff, "preserveEmbedded");
        assert!(kept.cmyk_icc_profile().as_deref() == Some(&*icc), "{side}");
        for policy in ["off", "preserveNumbers"] {
            let (_, blob) = place(&tiff, policy);
            assert!(blob.cmyk_icc_profile().is_none(), "{side} {policy}");
            let got = blob.cmyk().unwrap();
            assert_eq!((got.width, got.height), (side, side));
            assert!(got.data == inks.repeat(side as usize * side as usize), "{side} {policy}: the inks");
        }
        let (warnings, blob) = place(&tiff, "convert");
        assert_eq!(warnings, json!([]), "{side}");
        assert!(blob.cmyk_icc_profile().is_none(), "{side}: in the document's profile");
        let Some(Color::Cmyk { c, m, y, k }) = cms::working().tagged_cmyk(&own, inks.map(|v| f32::from(v) / 255.0)) else {
            panic!("the profile converts")
        };
        let want = [c, m, y, k].map(|v| (v * 255.0).round() as u8);
        assert!(want.iter().zip(inks).any(|(a, b)| a.abs_diff(b) > 5), "the profiles differ: {want:?}");
        let got = blob.cmyk().unwrap().data;
        assert_eq!(got.len(), 4 * side as usize * side as usize);
        for px in [&got[..4], &got[got.len() - 4..]] {
            assert!(px.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1), "{side}: {px:?}, not {want:?}");
        }
    }

    // A CMYK profile header with nothing a transform can be read from.
    let mut broken = vec![0u8; 400];
    broken[..4].copy_from_slice(&400u32.to_be_bytes());
    broken[12..16].copy_from_slice(b"prtr");
    broken[16..20].copy_from_slice(b"CMYK");
    broken[20..24].copy_from_slice(b"Lab ");
    broken[36..40].copy_from_slice(b"acsp");
    let tiff = magenta_cmyk_tiff(Some(&broken));
    let (warnings, blob) = place(&tiff, "convert");
    assert!(blob.bytes.as_slice() == tiff.as_slice(), "kept as it is");
    let warnings = warnings.as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].as_str().unwrap().contains("CMYK"), "{warnings:?}");
}

/// Under Convert to Working Space, an RGB document shows the inks of a linked CMYK image through the
/// profile its file embeds, whether Place, Relink or a data set links it, and Embed Image converts them.
/// Under Preserve Numbers it shows them through the document's profile, as it does embedded, so Place
/// has no warning. A CMYK document shows the inks through its own profile.
#[test]
fn a_linked_cmyk_image_shows_the_colors_convert_to_working_space_keeps() {
    if !in_own_process("color_settings::a_linked_cmyk_image_shows_the_colors_convert_to_working_space_keeps") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("linked-cmyk-convert");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let magenta = [0.0, 1.0, 0.0, 0.0];
    let rgb8 = |c: [f32; 3]| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
    let working = cms::working();
    let (own, plain) = (rgb8(working.with_cmyk_icc(&icc).unwrap().cmyk_to_srgb(magenta, false)), rgb8(working.cmyk_to_srgb(magenta, false)));
    assert!(own.iter().zip(plain).any(|(a, b)| (a - b).abs() > 10), "the profiles differ: {own:?} vs {plain:?}");
    let notes = |r: &serde_json::Value| {
        let warnings = r["warnings"].as_array().unwrap();
        warnings.iter().filter(|w| w.as_str().unwrap().contains("the linked image keeps its file's pixels")).count()
    };
    let untagged = dir.join("untagged.tif");
    std::fs::write(&untagged, magenta_cmyk_tiff(None)).unwrap();
    for (name, bytes) in magenta_cmyk_files(&icc) {
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        for (policy, through_own, color) in [("convert", true, own), ("preserveNumbers", false, plain)] {
            let mut s = session();
            exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": policy}));
            let check = |s: &Session, how: &str| {
                assert_eq!(shown_through_own(s), [through_own], "{name}, {policy}, {how}");
                let got = drawn_image(s);
                assert!(near_rgb(got, color), "{name}, {policy}, {how}: {got:?}, not {color:?}");
            };
            let r = exec(&mut s, "file.place", json!({"path": path, "link": true}));
            assert_eq!(notes(&r), usize::from(through_own), "{name}, {policy}: {r}");
            check(&s, "placed");
            let id = image_nodes(&s)[0].id.0;
            exec(&mut s, "links.relink", json!({"ids": [id], "path": untagged}));
            assert_eq!(shown_through_own(&s), [false], "it has no profile");
            exec(&mut s, "links.relink", json!({"ids": [id], "path": path}));
            check(&s, "relinked");
            exec(&mut s, "links.relink", json!({"ids": [id], "path": untagged}));
            exec(&mut s, "variable.define", json!({"name": "Photo", "kind": "image"}));
            exec(&mut s, "variable.bind", json!({"variable": "Photo", "ids": [id]}));
            exec(&mut s, "dataset.new", json!({"name": "Tagged", "values": {"Photo": path}}));
            exec(&mut s, "dataset.select", json!({"name": "Tagged"}));
            check(&s, "from a data set");
            exec(&mut s, "links.embed", json!({"ids": [id]}));
            assert_eq!(shown_through_own(&s), [false], "{name}, {policy}, embedded");
            assert_eq!(only_image(&s).0.cmyk_icc_profile(), None, "{name}, {policy}: in the document's profile");
        }
    }

    // The preview, which shows while the file is missing, has those colors too.
    let large = dir.join("large.tif");
    std::fs::write(&large, cmyk_tiff(300, [0, 255, 0, 0], Some(&icc))).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": large, "link": true}));
    let preview = image::load_from_memory(&only_image(&s).0.proxy.unwrap()).unwrap().to_rgb8();
    let got = preview.get_pixel(128, 128).0.map(i32::from);
    assert!(near_rgb(got, own), "preview {got:?}, not {own:?}");

    exec(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    let r = exec(&mut s, "file.place", json!({"path": large, "link": true}));
    assert_eq!((notes(&r), shown_through_own(&s)), (0, vec![false]), "{r}");
}

/// Whether the one image of the document in front is linked.
fn is_linked(s: &Session) -> bool {
    matches!(&image_nodes(s)[..], [n] if matches!(&n.kind, vectorcraft_doc::NodeKind::Image(im) if im.link.is_some()))
}

/// Under Convert to Working Space, a CMYK document converts the inks of a linked CMYK image from the
/// profile its file embeds into the document's, whether Place or Relink links it and each time the
/// file is read, as Place converts an embedded one.
#[test]
fn a_cmyk_document_converts_the_inks_of_a_linked_image() {
    if !in_own_process("color_settings::a_cmyk_document_converts_the_inks_of_a_linked_image") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("linked-cmyk-in-cmyk");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let (path, untagged) = (dir.join("magenta.tif"), dir.join("untagged.tif"));
    std::fs::write(&path, magenta_cmyk_tiff(Some(&icc))).unwrap();
    std::fs::write(&untagged, magenta_cmyk_tiff(None)).unwrap();
    let place = |file: &std::path::Path, link: bool| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "convert"}));
        exec(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
        exec(&mut s, "file.place", json!({"path": file, "link": link}));
        assert_eq!(is_linked(&s), link);
        s
    };
    let want = drawn_image(&place(&path, false));
    let raw = drawn_image(&place(&untagged, true));
    assert!(!near_rgb(want, raw), "the inks convert to others: {want:?}, {raw:?}");

    let mut s = place(&path, true);
    assert_eq!(drawn_image(&s), want, "placed");
    let id = image_nodes(&s)[0].id.0;
    std::fs::write(&path, cmyk_tiff(24, [0, 255, 0, 0], Some(&icc))).unwrap();
    assert_eq!(exec(&mut s, "links.update", json!({"ids": [id]}))["updated"], json!([id]));
    assert_eq!(drawn_image(&s), want, "read again");

    let mut s = place(&untagged, true);
    let id = image_nodes(&s)[0].id.0;
    exec(&mut s, "links.relink", json!({"ids": [id], "path": path}));
    assert_eq!(drawn_image(&s), want, "relinked");
    assert_eq!(only_image(&s).0.cmyk_icc_profile(), None, "in the document's profile");
}

fn unusable_linked_profile_notes(reply: &serde_json::Value) -> usize {
    reply["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .map(|note| note.matches(UNUSABLE_CMYK_PROFILE).count() + note.matches("can't be used for its CMYK colors").count())
        .sum()
}

#[test]
fn placing_a_linked_cmyk_image_reports_an_unusable_profile_once() {
    if !in_own_process("color_settings::placing_a_linked_cmyk_image_reports_an_unusable_profile_once") {
        return;
    }
    let _restore = restored_settings();
    let dir = fresh_dir("place-unusable-linked-profile");
    let (path, plain) = (dir.join("wrong-profile.tif"), dir.join("no-profile.tif"));
    let srgb = cms::icc_bytes(cms::SRGB).unwrap();
    std::fs::write(&path, magenta_cmyk_tiff(Some(&srgb))).unwrap();
    std::fs::write(&plain, magenta_cmyk_tiff(None)).unwrap();
    let place = |path: &std::path::Path, link| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "convert"}));
        exec(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
        let reply = exec(&mut s, "file.place", json!({"path": path, "link": link}));
        (unusable_linked_profile_notes(&reply), drawn_image(&s))
    };
    let (embedded_notes, embedded) = place(&path, false);
    let (linked_notes, linked) = place(&path, true);
    assert_eq!(linked_notes, embedded_notes);
    assert!(linked_notes > place(&plain, true).0);
    assert_eq!(linked, embedded);
    let [_, _, (name, psd)] = magenta_cmyk_files(&broken_cmyk_icc());
    let psd_path = dir.join(name);
    std::fs::write(&psd_path, psd).unwrap();
    assert_eq!(place(&psd_path, true).0, linked_notes);
}

#[test]
fn output_reports_a_recovered_linked_images_unusable_profile_once() {
    if !in_own_process("color_settings::output_reports_a_recovered_linked_images_unusable_profile_once") {
        return;
    }
    let _restore = restored_settings();
    let dir = fresh_dir("output-unusable-linked-profile");
    let path = dir.join("wrong-profile.tif");
    let srgb = cms::icc_bytes(cms::SRGB).unwrap();
    std::fs::write(&path, cmyk_tiff(300, [0, 255, 0, 0], Some(&srgb))).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "convert"}));
    exec(&mut s, "file.new", json!({"width": 600, "height": 400, "colorMode": "cmyk"}));
    let placed = exec(&mut s, "file.place", json!({"path": path, "at": [150, 200]}));
    exec(&mut s, "file.place", json!({"path": path, "at": [450, 200]}));
    for blob in std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.values_mut() {
        blob.bytes = blob.proxy.as_ref().unwrap().clone();
        assert!(blob.is_proxy());
    }
    for (command, params) in [("document.export", json!({"format": "pdf"})), ("file.print", json!({ "format": "pdf" }))] {
        let reply = exec(&mut s, command, params);
        let count = unusable_linked_profile_notes(&reply);
        assert!(count > 0, "{command}");
        assert_eq!(count, unusable_linked_profile_notes(&placed), "{command}");
    }
}

#[test]
fn a_data_set_reports_the_linked_color_note_once_like_relink() {
    if !in_own_process("color_settings::a_data_set_reports_the_linked_color_note_once_like_relink") {
        return;
    }
    let _restore = restored_settings();
    let dir = fresh_dir("dataset-unusable-linked-profile");
    let plain = dir.join("no-profile.tif");
    let tiff = dir.join("wrong-profile.tif");
    std::fs::write(&plain, magenta_cmyk_tiff(None)).unwrap();
    let srgb = cms::icc_bytes(cms::SRGB).unwrap();
    std::fs::write(&tiff, magenta_cmyk_tiff(Some(&srgb))).unwrap();
    let [_, _, (name, psd)] = magenta_cmyk_files(&broken_cmyk_icc());
    let psd_path = dir.join(name);
    std::fs::write(&psd_path, psd).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "convert"}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    for _ in 0..2 {
        exec(&mut s, "file.place", json!({"path": plain}));
    }
    let ids: Vec<_> = image_nodes(&s).iter().map(|node| node.id.0).collect();
    exec(&mut s, "variable.define", json!({"name": "Photo", "kind": "image"}));
    exec(&mut s, "variable.bind", json!({"variable": "Photo", "ids": ids}));
    for (row, path) in [("TIFF", tiff), ("PSD", psd_path)] {
        let relinked = exec(&mut s, "links.relink", json!({"path": path, "ids": ids}));
        exec(&mut s, "links.relink", json!({"path": plain, "ids": ids}));
        exec(&mut s, "dataset.new", json!({"name": row, "values": {"Photo": path}}));
        let selected = exec(&mut s, "dataset.select", json!({"name": row}));
        assert_eq!(selected["applied"], json!(ids.len()));
        let count = unusable_linked_profile_notes(&selected);
        assert_eq!(count, unusable_linked_profile_notes(&relinked), "{row}");
        assert_eq!(count, 1, "{row}");
    }
}

/// A PNG chunk of the type `kind` with `data`. It goes after the first 33 bytes of a PNG, its signature
/// and `IHDR`.
#[allow(clippy::unwrap_used, reason = "a test helper: data too long for a chunk fails the test")]
fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let body = [&kind[..], data].concat();
    [&u32::try_from(data.len()).unwrap().to_be_bytes()[..], &body, &crc32fast::hash(&body).to_be_bytes()].concat()
}

#[test]
fn a_turned_linked_png_keeps_its_named_color_space() {
    if !in_own_process("color_settings::a_turned_linked_png_keeps_its_named_color_space") {
        return;
    }
    let _restore = restored_settings();
    let dir = fresh_dir("turned-linked-png");
    let (plain, tagged) = (dir.join("plain.png"), dir.join("srgb.png"));
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(3, 2, image::Rgb(GREEN)).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = png.into_inner();
    let exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let turned = png_chunk(b"eXIf", exif);
    let padding = png_chunk(b"vpAg", &vec![0; vectorcraft_doc::source::HEAD]);
    let named = [&png[..33], &turned, &padding, &png_chunk(b"sRGB", &[0]), &png[33..]].concat();
    std::fs::write(&plain, [&png[..33], &turned, &padding, &png[33..]].concat()).unwrap();
    std::fs::write(&tagged, &named).unwrap();
    let place = |path: &std::path::Path| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "preserveEmbedded"}));
        exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
        let reply = exec(&mut s, "file.place", json!({"path": path}));
        assert_eq!(reply["warnings"], json!([]));
        let (_, pixels, _) = only_image(&s);
        assert!(pixels.height() > pixels.width());
        s
    };
    let mut placed_plain = place(&plain);
    let named_profile = only_image(&place(&tagged)).2;
    assert!(only_image(&placed_plain).2.is_some());
    assert!(named_profile.is_none());
    std::fs::write(&plain, named).unwrap();
    let id = image_nodes(&placed_plain)[0].id.0;
    assert_eq!(exec(&mut placed_plain, "links.update", json!({"ids": [id]}))["updated"], json!([id]));
    assert_eq!(only_image(&placed_plain).2, named_profile);
}

/// A BMP file of one 24-bit pixel with a header of `size` bytes, 108 or 124, of the color space type
/// `kind`.
fn typed_bmp(size: u32, kind: &[u8; 4]) -> Vec<u8> {
    let start = 14 + size;
    let mut file = b"BM".to_vec();
    for field in [start + 4, 0, start, size, 1, 1, 0x0018_0001, 0, 4] {
        file.extend(field.to_le_bytes());
    }
    file.resize(start as usize, 0);
    file[70..74].copy_from_slice(kind);
    file.extend([90, 20, 200, 0]);
    file
}

/// A BMP file whose header says that its colors are sRGB or calibrated RGB keeps them, and one that
/// says nothing about them takes the document's profile.
#[test]
fn a_bmp_that_names_its_color_space_keeps_its_colors() {
    if !in_own_process("color_settings::a_bmp_that_names_its_color_space_keeps_its_colors") {
        return;
    }
    let _restore = restored_settings();
    let dir = fresh_dir("typed-bmp");
    let path = dir.join("pixel.bmp");
    let profile_of = |size, kind| {
        std::fs::write(&path, typed_bmp(size, kind)).unwrap();
        let mut s = session();
        exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
        exec(&mut s, "file.place", json!({"path": path}));
        only_image(&s).2
    };
    let unnamed = profile_of(124, b" niW");
    assert_eq!(unnamed.as_deref(), Some(&cms::icc_bytes(cms::DISPLAY_P3).unwrap()[..]));
    for (size, kind) in [(124, b"BGRs"), (108, b"BGRs"), (108, b"\0\0\0\0")] {
        assert_eq!(profile_of(size, kind), None, "{size} {kind:?}");
    }
}

/// EXIF data whose ColorSpace is `value`. The first directory only names the Exif directory, which has
/// that tag.
fn exif_color_space(value: u16) -> Vec<u8> {
    let [low, high] = value.to_le_bytes();
    let first = [1, 0, 0x69, 0x87, 4, 0, 1, 0, 0, 0, 26, 0, 0, 0, 0, 0, 0, 0];
    let exif = [1, 0, 0x01, 0xa0, 3, 0, 1, 0, 0, 0, low, high, 0, 0, 0, 0, 0, 0];
    [&b"II\x2a\0\x08\0\0\0"[..], &first, &exif].concat()
}

/// RGB images of [`GREEN`] without an ICC profile: the name and the bytes of each file, and whether the
/// file says in another way that its numbers are sRGB.
#[allow(clippy::unwrap_used, reason = "a test helper: an image that can't be written fails the test")]
fn green_files_without_a_profile() -> Vec<(&'static str, Vec<u8>, bool)> {
    use craft_image_codecs::{ChannelLayout, Format, Image, encode};
    let encoded = |format, color_space| {
        let samples = GREEN.repeat((GREEN_SIDE * GREEN_SIDE) as usize);
        let mut image = Image::from_u8(GREEN_SIDE, GREEN_SIDE, ChannelLayout::Rgb, samples).unwrap();
        image.meta.exif = Some(exif_color_space(color_space));
        encode(&image, format, &Default::default()).unwrap()
    };
    let (jpeg, srgb) = (untagged_green_jpeg(), exif_color_space(1));
    let named = jpeg_with_exif(&jpeg, &srgb);
    // The EXIF data comes after the bytes at the start of a file that are read to tell its format.
    let comment = vec![0; vectorcraft_doc::source::HEAD / 2];
    let far = (0..2).fold(named.clone(), |file, _| jpeg_with_segment(&file, 0xfe, &comment));
    let png = untagged_green_png();
    let gamma = png_chunk(b"gAMA", &45_455u32.to_be_bytes());
    let chromaticities = [31_270u32, 32_900, 64_000, 33_000, 30_000, 60_000, 15_000, 6_000].map(u32::to_be_bytes).concat();
    vec![
        ("named.jpg", named, true),
        ("far.jpg", far, true),
        ("uncalibrated.jpg", jpeg_with_exif(&jpeg, &exif_color_space(0xffff)), false),
        // The data ends within the Exif directory.
        ("damaged.jpg", jpeg_with_exif(&jpeg, &srgb[..30]), false),
        ("named.webp", encoded(Format::WebP, 1), true),
        ("uncalibrated.webp", encoded(Format::WebP, 0xffff), false),
        ("named.tif", encoded(Format::Tiff, 1), true),
        ("uncalibrated.tif", encoded(Format::Tiff, 0xffff), false),
        ("named.png", [&png[..33], &gamma, &png_chunk(b"cHRM", &chromaticities), &png[33..]].concat(), true),
        ("gamma.png", [&png[..33], &gamma, &png[33..]].concat(), false),
    ]
}

/// A session whose document is assigned the RGB profile Display P3.
fn display_p3_session() -> Session {
    let mut s = session();
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
    s
}

/// Checks that the one image of the document in front has the numbers [`GREEN`]: without a profile, as
/// sRGB, when its file `named` that space, else with the profile Display P3.
#[allow(clippy::unwrap_used, reason = "a test helper: a built-in profile that can't be read fails the test")]
fn check_green_in_srgb_or_p3(s: &Session, named: bool, what: &str) {
    let p3 = cms::icc_bytes(cms::DISPLAY_P3).unwrap();
    let numbers = GREEN.map(i32::from);
    let in_p3 = green_through(&p3, &cms::working());
    assert!(!near_rgb(in_p3, numbers), "the profiles differ: {in_p3:?}");
    let (_, pixels, icc) = only_image(s);
    assert!(icc.as_deref() == (!named).then_some(&*p3), "{what}: the profile");
    for px in end_pixels(&pixels) {
        assert!(near_rgb(px, numbers), "{what}: {px:?}, not {numbers:?}");
    }
    let (got, want) = (drawn_image(s), if named { numbers } else { in_p3 });
    assert!(near_rgb(got, want), "{what}: shown as {got:?}, not {want:?}");
}

/// A placed image whose file says without a profile that its numbers are sRGB keeps its colors in a
/// document of another RGB profile, linked or embedded. The numbers of the others are the document's.
#[test]
fn a_placed_image_that_names_srgb_keeps_its_colors() {
    if !in_own_process("color_settings::a_placed_image_that_names_srgb_keeps_its_colors") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("names-srgb");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    for (name, file, named) in green_files_without_a_profile() {
        let path = dir.join(name);
        std::fs::write(&path, file).unwrap();
        for link in [true, false] {
            let mut s = display_p3_session();
            let r = exec(&mut s, "file.place", json!({"path": path, "link": link}));
            assert_eq!(r["warnings"], json!([]), "{name}, link: {link}");
            check_green_in_srgb_or_p3(&s, named, &format!("{name}, link: {link}"));
        }
    }
}

/// Every command that reads an image file for an image already in the document looks for the color space
/// in its EXIF data, and Update Links does so again when another file is at the path.
#[test]
fn a_jpeg_is_asked_for_its_color_space_each_time_it_is_read() {
    if !in_own_process("color_settings::a_jpeg_is_asked_for_its_color_space_each_time_it_is_read") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("names-srgb-again");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (path, first) = (dir.join("photo.jpg"), dir.join("first.png"));
    std::fs::write(&first, green_png(&cms::icc_bytes(cms::SRGB).unwrap())).unwrap();
    let [srgb, uncalibrated] = [1, 0xffff].map(|color_space| jpeg_with_exif(&untagged_green_jpeg(), &exif_color_space(color_space)));
    for (file, other, named) in [(&srgb, &uncalibrated, true), (&uncalibrated, &srgb, false)] {
        let check = |s: &Session, named: bool, how: &str| check_green_in_srgb_or_p3(s, named, &format!("{how}, names sRGB: {named}"));
        std::fs::write(&path, file).unwrap();
        let mut s = display_p3_session();
        exec(&mut s, "file.place", json!({"path": first}));
        let id = image_nodes(&s)[0].id.0;
        exec(&mut s, "links.relink", json!({"ids": [id], "path": path}));
        check(&s, named, "relinked");
        check(&opened_again(&mut s, &dir), named, "the document opened again");
        std::fs::write(&path, other).unwrap();
        assert_eq!(exec(&mut s, "links.update", json!({"ids": [id]}))["updated"], json!([id]));
        check(&s, !named, "updated from the other file");
        exec(&mut s, "links.embed", json!({"ids": [id]}));
        check(&s, !named, "embedded");
        exec(&mut s, "links.replaceEmbedded", json!({"ids": [id], "dataBase64": b64(file)}));
        check(&s, named, "replaced");
    }
}

/// An image file that names sRGB without a profile isn't missing one when it opens: the profile that an
/// answer assigns to a file without one goes neither to the document nor to the image.
#[test]
fn an_opened_image_file_that_names_srgb_takes_no_assigned_profile() {
    if !in_own_process("color_settings::an_opened_image_file_that_names_srgb_takes_no_assigned_profile") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("names-srgb-open");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let used = json!({"issue": "missing", "model": "rgb", "choice": "assign"});
    for (name, file, named) in green_files_without_a_profile() {
        let path = dir.join(name);
        std::fs::write(&path, file).unwrap();
        let mut s = session();
        let r = exec(&mut s, "document.open", json!({"path": path, "profileChoice": "assign", "assignProfile": cms::DISPLAY_P3}));
        assert_eq!(r.get("profileChoice"), (!named).then_some(&used), "{name}");
        let ds = s.doc().unwrap();
        assert_eq!(ds.is_dirty(), !named, "{name}: unsaved changes");
        assert_eq!(doc_profiles(&ds.doc).0.as_deref(), (!named).then_some(cms::DISPLAY_P3), "{name}");
        check_green_in_srgb_or_p3(&s, named, name);
    }
}

/// `s` saved in `dir` and opened again from there.
fn opened_again(s: &mut Session, dir: &std::path::Path) -> Session {
    let document = dir.join("saved.vectorcraft");
    exec(s, "file.saveAs", json!({"path": document}));
    let mut again = session();
    exec(&mut again, "document.open", json!({"path": document}));
    again
}

/// Under Off, the RGB numbers of a linked image show through the document's profile, as an embedded
/// image's do, however it is linked, after each read of its file and while the file is missing. The
/// link keeps this when the policy changes.
#[test]
fn a_linked_rgb_image_under_off_shows_its_numbers_in_the_document() {
    if !in_own_process("color_settings::a_linked_rgb_image_under_off_shows_its_numbers_in_the_document") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("linked-rgb-off");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    // Larger than a preview, so that the document saves one.
    let green = |side: u32| tagged_png(&image::RgbImage::from_pixel(side, side, image::Rgb(GREEN)).into(), &icc);
    let (path, other) = (dir.join("green.png"), dir.join("white.png"));
    std::fs::write(&path, green(300)).unwrap();
    std::fs::write(&other, tagless_png()).unwrap();
    let numbers = GREEN.map(i32::from);
    let own = green_through(&icc, &cms::working());
    assert!(!near_rgb(own, numbers), "the profiles differ: {own:?}");
    let check = |s: &Session, how: &str| {
        assert!(is_linked(s), "{how}");
        let got = drawn_image(s);
        assert!(near_rgb(got, numbers), "{how}: {got:?}, not {numbers:?}");
    };

    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "off"}));
    let r = exec(&mut s, "file.place", json!({"path": path}));
    assert_eq!(r["warnings"], json!([]), "it has the colors of an embedded one");
    check(&s, "placed");
    let id = image_nodes(&s)[0].id.0;
    exec(&mut s, "links.relink", json!({"ids": [id], "path": other}));
    exec(&mut s, "variable.define", json!({"name": "Photo", "kind": "image"}));
    exec(&mut s, "variable.bind", json!({"variable": "Photo", "ids": [id]}));
    exec(&mut s, "dataset.new", json!({"name": "Green", "values": {"Photo": path}}));
    exec(&mut s, "dataset.select", json!({"name": "Green"}));
    check(&s, "from a data set");
    exec(&mut s, "links.relink", json!({"ids": [id], "path": other}));
    exec(&mut s, "links.relink", json!({"ids": [id], "path": path}));
    check(&s, "relinked");

    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "preserveEmbedded"}));
    std::fs::write(&path, green(320)).unwrap();
    assert_eq!(exec(&mut s, "links.update", json!({"ids": [id]}))["updated"], json!([id]));
    check(&s, "read again under another policy");
    let opened = opened_again(&mut s, &dir);
    assert!(!only_image(&opened).0.is_proxy(), "its file was read");
    check(&opened, "opened again");
    std::fs::remove_file(&path).unwrap();
    let mut missing = opened_again(&mut s, &dir);
    assert!(only_image(&missing).0.is_proxy(), "its file is missing");
    check(&missing, "with its preview");

    std::fs::write(&path, green(320)).unwrap();
    let id = image_nodes(&missing)[0].id.0;
    exec(&mut missing, "links.embed", json!({"ids": [id]}));
    let got = drawn_image(&missing);
    assert!(!is_linked(&missing) && near_rgb(got, numbers), "embedded: {got:?}, not {numbers:?}");
}

/// The RGB numbers of a file without a profile are read in the document's RGB profile under every
/// policy: Place gives the image that profile, linked or embedded, and so do Relink and Replace Image.
/// In an sRGB document the image keeps its file's bytes, and a PNG that says its colors are sRGB keeps
/// them in every document.
#[test]
fn an_rgb_image_without_a_profile_takes_the_documents() {
    if !in_own_process("color_settings::an_rgb_image_without_a_profile_takes_the_documents") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("untagged-rgb");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let png = untagged_green_png();
    let marked = vectorcraft_render::encode::png::with_srgb(png.clone());
    let red = tagged_png(&image::RgbImage::from_pixel(8, 8, image::Rgb([255, 0, 0])).into(), &cms::icc_bytes(cms::SRGB).unwrap());
    let (path, srgb, first) = (dir.join("green.png"), dir.join("srgb.png"), dir.join("red.png"));
    for (file, bytes) in [(&path, &png), (&srgb, &marked), (&first, &red)] {
        std::fs::write(file, bytes).unwrap();
    }
    let p3 = cms::icc_bytes(cms::DISPLAY_P3).unwrap();
    let numbers = GREEN.map(i32::from);
    let in_p3 = green_through(&p3, &cms::working());
    assert!(!near_rgb(in_p3, numbers), "the profiles differ: {in_p3:?}");
    let start = |policy: &str, profile: &str| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": policy}));
        exec(&mut s, "edit.assignProfile", json!({"rgb": profile}));
        s
    };
    let check = |s: &Session, how: &str| {
        let (_, pixels, kept) = only_image(s);
        assert_eq!(kept.as_deref(), Some(&*p3), "{how}");
        assert_eq!(end_pixels(&pixels), [numbers; 2], "{how}");
        let got = drawn_image(s);
        assert!(near_rgb(got, in_p3), "{how}: {got:?}, not {in_p3:?}");
    };
    for policy in ["off", "preserveEmbedded", "convert"] {
        for link in [true, false] {
            let how = format!("{policy}, link: {link}");
            let mut s = start(policy, cms::DISPLAY_P3);
            let r = exec(&mut s, "file.place", json!({"path": path, "link": link}));
            assert_eq!(r["warnings"], json!([]), "{how}");
            assert_eq!(is_linked(&s), link, "{how}");
            check(&s, &how);

            let mut s = start(policy, cms::SRGB);
            exec(&mut s, "file.place", json!({"path": path, "link": link}));
            assert!(only_image(&s).0.bytes.as_slice() == png.as_slice(), "{how}: in an sRGB document");
            let mut s = start(policy, cms::DISPLAY_P3);
            exec(&mut s, "file.place", json!({"path": srgb, "link": link}));
            assert!(only_image(&s).0.bytes.as_slice() == marked.as_slice(), "{how}: marked as sRGB");
        }
        let mut s = start(policy, cms::DISPLAY_P3);
        exec(&mut s, "file.place", json!({"path": first}));
        let id = image_nodes(&s)[0].id.0;
        exec(&mut s, "links.relink", json!({"ids": [id], "path": path}));
        check(&s, &format!("{policy}, relinked"));
        exec(&mut s, "links.embed", json!({"ids": [id]}));
        check(&s, &format!("{policy}, relinked and embedded"));
        let mut s = start(policy, cms::DISPLAY_P3);
        exec(&mut s, "file.place", json!({"path": first, "link": false}));
        let id = image_nodes(&s)[0].id.0;
        exec(&mut s, "links.replaceEmbedded", json!({"ids": [id], "dataBase64": b64(&png)}));
        check(&s, &format!("{policy}, replaced"));
    }

    // The link keeps the profile it was made with, and an image read ahead of Place takes the one the
    // document has when it is placed.
    let mut s = start("preserveEmbedded", cms::DISPLAY_P3);
    exec(&mut s, "file.place", json!({"path": path}));
    check(&opened_again(&mut s, &dir), "opened again");
    let mut s = start("preserveEmbedded", cms::SRGB);
    let read = s.prepare_place(&json!({"path": path})).unwrap().read().unwrap();
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
    s.place_read(read).unwrap();
    check(&s, "read ahead");
}

/// The files that the SVG in the reply `r` shows, in order; none for a reply without text.
fn hrefs(r: &serde_json::Value) -> Vec<&str> {
    r["text"].as_str().unwrap_or_default().split("href=\"").skip(1).filter_map(|rest| rest.split('"').next()).collect()
}

/// An SVG with linked images holds the pixels of an image whose colors the document makes otherwise
/// than its file, and links to the file of one that shows the file's own colors.
#[test]
fn an_svg_links_only_to_files_that_show_the_colors_of_the_document() {
    if !in_own_process("color_settings::an_svg_links_only_to_files_that_show_the_colors_of_the_document") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("svg-linked-policy");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    // Larger than a preview, so that the document saves one.
    let green = |profile: &str| tagged_png(&image::RgbImage::from_pixel(300, 20, image::Rgb(GREEN)).into(), &cms::icc_bytes(profile).unwrap());
    let path = dir.join("green.png");
    let links_to_file = |s: &mut Session| {
        let r = exec(s, "document.serialize", json!({"format": "svg", "images": "link", "preserveEditing": false}));
        let links = hrefs(&r).iter().map(|href| href.ends_with("green.png")).collect::<Vec<_>>();
        (links, r["warnings"].as_array().map_or(0, Vec::len))
    };
    // Under Off, an sRGB file shows its own colors in an sRGB document.
    for (policy, profile, links) in [("preserveEmbedded", cms::WIDE_GAMUT_RGB, true), ("off", cms::WIDE_GAMUT_RGB, false), ("off", cms::SRGB, true)] {
        std::fs::write(&path, green(profile)).unwrap();
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": policy}));
        exec(&mut s, "file.place", json!({"path": path}));
        assert_eq!(links_to_file(&mut s), (vec![links], 0), "{policy}, {profile}");
        if !links {
            exec(&mut s, "file.saveAs", json!({"path": dir.join("saved.vectorcraft")}));
            std::fs::remove_file(&path).unwrap();
            let mut missing = opened_again(&mut s, &dir);
            assert!(only_image(&missing).0.is_proxy(), "the file is missing");
            assert_eq!(links_to_file(&mut missing), (vec![false], 1), "the preview, with a warning");
        }
    }
}

#[test]
fn shared_link_previews_recover_each_color_rule() {
    if !in_own_process("color_settings::shared_link_previews_recover_each_color_rule") {
        return;
    }
    use vectorcraft_doc::{LinkedPixels, NodeKind};
    let _restore = restored_settings();
    let dir = fresh_dir("shared-link-preview-colors");
    let path = dir.join("green.png");
    let icc = cms::icc_bytes(cms::SRGB).unwrap();
    std::fs::write(&path, tagged_png(&image::RgbImage::from_pixel(300, 40, image::Rgb(GREEN)).into(), &icc)).unwrap();

    let mut s = session();
    exec(&mut s, "file.new", json!({"width": 700, "height": 400}));
    for (policy, x) in [("preserveEmbedded", 150), ("off", 350), ("off", 550)] {
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": policy, "rgb": cms::SRGB}));
        exec(&mut s, "file.place", json!({"path": path, "at": [x, 200]}));
    }
    let mut images = image_nodes(&s);
    images.sort_by_key(|n| n.id);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Image(im) = &mut doc.node_mut(images[2].id).unwrap().kind else { panic!("an image") };
    im.link.as_mut().unwrap().pixels = LinkedPixels::Numbers { rgb: cms::DISPLAY_P3.to_owned() };
    let original_key = im.key.clone();
    assert_eq!(doc.images.len(), 1, "all three links start with shared pixels");

    let opened = opened_again(&mut s, &dir);
    let doc = &opened.doc().unwrap().doc;
    let mut images = image_nodes(&opened);
    images.sort_by_key(|n| n.id);
    let keys: Vec<_> = images
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Image(im) => Some(&im.key),
            _ => None,
        })
        .collect();
    assert_eq!(keys[0], &original_key);
    assert_eq!(keys[0], keys[1], "equal colors share an image");
    assert_ne!(keys[0], keys[2], "different colors have a separate image");
    assert_ne!(doc.images[keys[0]].bytes, doc.images[keys[2]].bytes);

    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let blob = doc.images.get_mut(&original_key).unwrap();
    blob.bytes = blob.proxy.as_ref().unwrap().clone();
    assert!(blob.is_proxy());
    let reply = exec(&mut s, "document.serialize", json!({"format": "svg", "images": "embed", "preserveEditing": false}));
    let embedded: std::collections::BTreeSet<_> = reply["text"]
        .as_str()
        .unwrap()
        .split("href=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .filter(|href| href.starts_with("data:image/"))
        .collect();
    assert_eq!(embedded.len(), 2, "output holds both sets of colors");
}

#[test]
fn missing_links_keep_their_shared_preview_in_either_order() {
    if !in_own_process("color_settings::missing_links_keep_their_shared_preview_in_either_order") {
        return;
    }
    use vectorcraft_doc::{LinkedPixels, NodeKind};
    let _restore = restored_settings();
    for missing in [0, 1] {
        let dir = fresh_dir("missing-shared-link-preview");
        let paths = [dir.join("first.png"), dir.join("second.png")];
        let icc = cms::icc_bytes(cms::SRGB).unwrap();
        let png = tagged_png(&image::RgbImage::from_pixel(300, 40, image::Rgb(GREEN)).into(), &icc);
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "preserveEmbedded", "rgb": cms::SRGB}));
        let ids = paths.each_ref().map(|path| {
            std::fs::write(path, &png).unwrap();
            let placed = exec(&mut s, "file.place", json!({"path": path, "link": true}));
            vectorcraft_doc::NodeId(placed["ids"][0].as_u64().unwrap())
        });
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Image(im) = &mut doc.node_mut(ids[1 - missing]).unwrap().kind else { panic!("an image") };
        im.link.as_mut().unwrap().pixels = LinkedPixels::Numbers { rgb: cms::DISPLAY_P3.to_owned() };
        let original_key = im.key.clone();
        let preview = doc.images[&original_key].proxy.clone().unwrap();
        assert_eq!(doc.images.len(), 1);
        std::fs::remove_file(&paths[missing]).unwrap();

        let opened = opened_again(&mut s, &dir);
        let doc = &opened.doc().unwrap().doc;
        let keys = ids.map(|id| {
            let NodeKind::Image(im) = &doc.node(id).unwrap().kind else { panic!("an image") };
            &im.key
        });
        assert_eq!(keys[missing], &original_key);
        assert_eq!(doc.images[keys[missing]].bytes, preview);
        assert_ne!(keys[1 - missing], keys[missing]);
        assert!(!doc.images[keys[1 - missing]].is_proxy());
    }
}

#[test]
fn svg_embeds_a_color_policy_link_when_the_source_changes() {
    if !in_own_process("color_settings::svg_embeds_a_color_policy_link_when_the_source_changes") {
        return;
    }
    let _restore = restored_settings();
    let dir = fresh_dir("svg-changed-policy-source");
    let path = dir.join("green.png");
    let green =
        |profile: &str, width| tagged_png(&image::RgbImage::from_pixel(width, 40, image::Rgb(GREEN)).into(), &cms::icc_bytes(profile).unwrap());
    std::fs::write(&path, green(cms::SRGB, 300)).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "off", "rgb": cms::SRGB}));
    exec(&mut s, "file.place", json!({"path": path}));
    let svg = |s: &mut Session| exec(s, "document.serialize", json!({"format": "svg", "images": "link", "preserveEditing": false}));
    let unchanged = svg(&mut s);
    let links: Vec<_> = hrefs(&unchanged).iter().map(|href| href.ends_with("green.png")).collect();
    assert_eq!(links, [true], "an unchanged file supplies the same colors");
    std::fs::write(&path, green(cms::WIDE_GAMUT_RGB, 320)).unwrap();
    let changed = svg(&mut s);
    let sidecar = changed["linked"][0]["name"].as_str().unwrap();
    assert_eq!(hrefs(&changed), [sidecar], "the changed file supplies different colors, so the SVG uses the exported pixels");
}

/// Under Off, a linked image whose file has the document's profile keeps showing its numbers when the
/// file is saved with another one, and Update Links reports a JPEG whose pixels are cut short.
#[test]
fn a_link_made_under_off_reads_the_numbers_of_every_later_file() {
    if !in_own_process("color_settings::a_link_made_under_off_reads_the_numbers_of_every_later_file") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("linked-off-later");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let path = dir.join("green.jpg");
    std::fs::write(&path, green_jpeg(&cms::icc_bytes(cms::SRGB).unwrap())).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "off"}));
    exec(&mut s, "file.place", json!({"path": path}));
    let first = drawn_image(&s);
    let wide = green_jpeg(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap());
    std::fs::write(&path, &wide).unwrap();
    let ids = json!({"ids": [image_nodes(&s)[0].id.0]});
    assert_eq!(exec(&mut s, "links.update", ids.clone())["updated"], ids["ids"]);
    let got = drawn_image(&s);
    assert!(near_rgb(got, first), "{got:?}, not {first:?}");

    // Two links that show one file alike and take other colors from it later are read apart.
    std::fs::write(&path, green_jpeg(&cms::icc_bytes(cms::SRGB).unwrap())).unwrap();
    let mut both = session();
    for policy in ["preserveEmbedded", "off"] {
        exec(&mut both, "edit.colorSettings", json!({"rgbPolicy": policy}));
        exec(&mut both, "file.place", json!({"path": path}));
    }
    let keys = |s: &Session| {
        let key = |n: &vectorcraft_doc::Node| if let vectorcraft_doc::NodeKind::Image(im) = &n.kind { im.key.clone() } else { String::new() };
        image_nodes(s).iter().map(key).collect::<std::collections::BTreeSet<_>>().len()
    };
    assert_eq!(keys(&both), 1, "one image");
    std::fs::write(&path, &wide).unwrap();
    exec(&mut both, "links.update", json!({}));
    assert_eq!(keys(&both), 2, "with the profile of the file and without it");

    // The scan starts at the last SOS marker.
    let scan = wide.windows(2).rposition(|w| w == [0xff, 0xda]).unwrap();
    std::fs::write(&path, &wide[..scan]).unwrap();
    let kept = only_image(&s).0;
    let updated = s.execute("links.update", &ids);
    assert!(updated.is_err() || updated.as_ref().is_ok_and(|r| r["updated"] == json!([])), "{updated:?}");
    assert!(only_image(&s).0.bytes == kept.bytes, "the image stays");
}

/// Place and Update Links read the palette of a Targa file alike: an unchanged file keeps its image.
#[test]
fn a_targa_palette_of_grays_is_read_alike_by_place_and_update() {
    if !in_own_process("color_settings::a_targa_palette_of_grays_is_read_alike_by_place_and_update") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("linked-targa-palette");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let path = dir.join("grays.tga");
    // 2 x 2 pixels of 8 bits, with a palette of two 24-bit colors.
    let header = [0, 1, 1, 0, 0, 2, 0, 24, 0, 0, 0, 0, 2, 0, 2, 0, 8, 0];
    std::fs::write(&path, [&header[..], &[90, 90, 90, 200, 200, 200], &[0, 1, 1, 0]].concat()).unwrap();
    let mut s = session();
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
    exec(&mut s, "file.place", json!({"path": path}));
    let placed = only_image(&s);
    let ids = json!({"ids": [image_nodes(&s)[0].id.0]});
    assert_eq!(exec(&mut s, "links.update", ids.clone())["updated"], ids["ids"]);
    let updated = only_image(&s);
    assert_eq!((updated.0.content_key(), updated.2), (placed.0.content_key(), placed.2));
}

/// Update Links says when the profile a link names is not loaded any more.
#[test]
fn a_link_whose_profile_is_gone_is_read_with_a_warning() {
    if !in_own_process("color_settings::a_link_whose_profile_is_gone_is_read_with_a_warning") {
        return;
    }
    const NAME: &str = "Gone";
    let _g = settings();
    let dir = fresh_dir("linked-profile-gone");
    let _reset = ColorSettingsReset { profile: Some(NAME), paths: vec![] };
    let (icc, path) = (dir.join("gone.icc"), dir.join("green.png"));
    std::fs::write(&icc, icc_named(NAME)).unwrap();
    std::fs::write(&path, untagged_green_png()).unwrap();
    let mut s = session();
    exec(&mut s, "color.loadProfile", json!({"path": icc}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": NAME}));
    exec(&mut s, "file.place", json!({"path": path}));
    let ids = json!({"ids": [image_nodes(&s)[0].id.0]});
    let named = |r: &serde_json::Value| r["warnings"].as_array().map_or(0, |w| w.iter().filter(|w| w.as_str().unwrap().contains(NAME)).count());
    assert_eq!(named(&exec(&mut s, "links.update", ids.clone())), 0);
    exec(&mut s, "edit.assignProfile", json!({"rgb": null}));
    cms::unregister_icc(NAME);
    assert_eq!(named(&exec(&mut s, "links.update", ids)), 1);
}

/// The inks of a linked image are converted with the rendering intent and the black-point compensation
/// Color Settings had when it was linked, also when its file is read after they change.
#[test]
fn a_linked_cmyk_image_keeps_the_intent_it_converts_with() {
    if !in_own_process("color_settings::a_linked_cmyk_image_keeps_the_intent_it_converts_with") {
        return;
    }
    let _g = restored_settings();
    let dir = fresh_dir("linked-cmyk-intent");
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let path = dir.join("inks.tif");
    // Paper and dark inks, which the intents and black-point compensation convert to other amounts.
    std::fs::write(&path, cmyk_tiff(16, [40, 30, 30, 235], Some(&icc))).unwrap();
    let absolute = json!({"cmykPolicy": "convert", "intent": "absoluteColorimetric", "bpc": false});
    let relative = json!({"cmykPolicy": "convert", "intent": "relativeColorimetric", "bpc": true});
    let place = |settings: &serde_json::Value| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", settings.clone());
        exec(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
        exec(&mut s, "file.place", json!({"path": path}));
        s
    };
    let other = only_image(&place(&absolute)).0.content_key();
    let mut s = place(&relative);
    let first = only_image(&s).0.content_key();
    assert_ne!(first, other, "the settings convert the inks to other amounts");
    exec(&mut s, "edit.colorSettings", absolute);
    let ids = json!({"ids": [image_nodes(&s)[0].id.0]});
    assert_eq!(exec(&mut s, "links.update", ids.clone())["updated"], ids["ids"]);
    assert_eq!(only_image(&s).0.content_key(), first, "converted as before");
}

/// A linked CMYK image that Embed Image can't convert, such as for lack of memory, keeps its inks and its
/// profile and shows the same colors as before, with a warning.
#[test]
fn a_cmyk_image_that_cant_be_converted_keeps_showing_through_its_profile() {
    if !in_own_process("color_settings::a_cmyk_image_that_cant_be_converted_keeps_showing_through_its_profile") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("embed-cmyk-unconverted");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let path = dir.join("magenta.tif");
    std::fs::write(&path, magenta_cmyk_tiff(Some(&icc))).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": path, "link": true}));
    let before = drawn_image(&s);
    let ids = json!({"ids": [image_nodes(&s)[0].id.0]});
    let job = s.prepare_embed(&ids).unwrap();
    let read = vectorcraft_doc::cmyk::with_image_room(1, || job.read()).unwrap();
    s.hand_in_embed(Some(read));
    let r = exec(&mut s, "links.embed", ids);
    let warnings = r["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].as_str().unwrap().contains("did not change the image"), "{warnings:?}");
    assert_eq!(only_image(&s).0.cmyk_icc_profile().as_deref(), Some(&*icc));
    assert_eq!((shown_through_own(&s), drawn_image(&s)), (vec![true], before));
}

/// A linked image keeps its file's pixels and profile, with a warning, until Embed Image applies
/// the policy in force; one undo step links it again.
#[test]
fn a_linked_image_takes_the_policy_when_it_is_embedded() {
    if !in_own_process("color_settings::a_linked_image_takes_the_policy_when_it_is_embedded") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("linked-policy");
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    std::fs::create_dir_all(&dir).unwrap();
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let (path, png) = (dir.join("green.png"), green_png(&icc));
    std::fs::write(&path, &png).unwrap();
    let own = green_through(&icc, &cms::working());
    let linked = |s: &Session| match &image_nodes(s)[0].kind {
        vectorcraft_doc::NodeKind::Image(im) => im.link.is_some(),
        _ => false,
    };

    let mut s = session();
    let r = exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    assert_eq!(r["warnings"], json!([]), "Preserve Embedded Profiles");
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    let r = exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    let warnings = r["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].as_str().unwrap().contains("linked image keeps its file's pixels: Color Settings' RGB policy"), "{warnings:?}");
    assert!(linked(&s) && only_image(&s).0.bytes.as_slice() == png.as_slice());

    let id = image_nodes(&s)[0].id;
    let r = exec(&mut s, "links.embed", json!({"ids": [id.0]}));
    assert_eq!((&r["embedded"], r.get("warnings")), (&json!([id.0]), None));
    assert!(!linked(&s));
    let (_, pixels, kept) = only_image(&s);
    assert_eq!(kept, None);
    for px in end_pixels(&pixels) {
        assert!(near_rgb(px, own), "{px:?}, not {own:?}");
    }
    exec(&mut s, "edit.undo", json!({}));
    assert!(linked(&s) && only_image(&s).0.bytes.as_slice() == png.as_slice(), "linked to the file again");
}

/// An image read apart from the session is placed by the document's profile and the policy in force
/// when it is placed, not by the ones Place started with, from what was read of its file: the file
/// is gone by then.
#[test]
fn a_placed_image_follows_a_profile_assigned_while_its_file_is_read() {
    if !in_own_process("color_settings::a_placed_image_follows_a_profile_assigned_while_its_file_is_read") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-while-read");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let path = dir.join("green.png");
    std::fs::write(&path, green_png(&icc)).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    let read = s.prepare_place(&json!({"path": path.to_str().unwrap(), "link": false})).unwrap().read().unwrap();
    std::fs::remove_file(&path).unwrap();
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
    s.place_read(read).unwrap();
    let (_, pixels, kept) = only_image(&s);
    assert_eq!(kept.as_deref(), Some(&*cms::icc_bytes(cms::DISPLAY_P3).unwrap()));
    let in_p3 = green_through(&icc, &cms::for_document(Some(cms::DISPLAY_P3), None));
    for px in end_pixels(&pixels) {
        assert!(near_rgb(px, in_p3), "{px:?}, not {in_p3:?}");
    }
}

/// Loading a profile file again gives the document another RGB profile under the same name: an image
/// read or copied before that converts into the new one.
#[test]
fn an_image_read_or_copied_before_its_profile_is_loaded_again_converts_into_the_new_one() {
    if !in_own_process("color_settings::an_image_read_or_copied_before_its_profile_is_loaded_again_converts_into_the_new_one") {
        return;
    }
    const NAME: &str = "Same Name";
    let _g = settings();
    let dir = fresh_dir("policy-profile-loaded-again");
    let _reset = ColorSettingsReset { profile: Some(NAME), paths: vec![] };
    let path = dir.join("same.icc");
    let load = |s: &mut Session, builtin: &str| {
        std::fs::write(&path, icc_profile_named(builtin, NAME).unwrap()).unwrap();
        assert_eq!(exec(s, "color.loadProfile", json!({"path": path.to_str().unwrap()}))["name"], NAME);
    };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let data = b64(&green_png(&icc));
    for paste in [false, true] {
        let mut s = session();
        load(&mut s, cms::DISPLAY_P3);
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
        exec(&mut s, "edit.assignProfile", json!({"rgb": NAME}));
        let before = green_through(&icc, &cms::for_document(Some(NAME), None));
        let read = if paste {
            exec(&mut s, "clipboard.importImage", json!({"dataBase64": data}));
            None
        } else {
            Some(s.prepare_place(&json!({"name": "green.png", "dataBase64": data})).unwrap().read().unwrap())
        };
        load(&mut s, cms::PROPHOTO_RGB);
        let after = green_through(&icc, &cms::for_document(Some(NAME), None));
        assert!(!near_rgb(before, after), "the profiles differ: {before:?}, {after:?}");
        match read {
            Some(read) => drop(s.place_read(read).unwrap()),
            None => drop(exec(&mut s, "edit.paste", json!({}))),
        }
        for px in end_pixels(&only_image(&s).1) {
            assert!(near_rgb(px, after), "paste: {paste}: {px:?}, not {after:?}");
        }
    }
}

/// The images [`Session::prepare_embed`] reads and converts apart from the session are embedded as
/// `links.embed` embeds them at once, also when the document gets another profile meanwhile. With no
/// policy to follow, the command runs at once.
#[test]
fn images_converted_ahead_embed_as_at_once() {
    if !in_own_process("color_settings::images_converted_ahead_embed_as_at_once") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-ahead");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let path = dir.join("green.png");
    std::fs::write(&path, green_png(&icc)).unwrap();
    let linked = |policy: &str| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": policy}));
        exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
        s
    };
    assert!(linked("preserveEmbedded").prepare_embed(&json!({})).is_none());
    for assigned in [None, Some(cms::DISPLAY_P3)] {
        let assign = |s: &mut Session| {
            if let Some(name) = assigned {
                exec(s, "edit.assignProfile", json!({"rgb": name}));
            }
        };
        let mut at_once = linked("convert");
        assign(&mut at_once);
        exec(&mut at_once, "links.embed", json!({}));

        let mut s = linked("convert");
        let job = s.prepare_embed(&json!({})).unwrap();
        let ids = job.ids();
        assert_eq!((job.name(), ids.len()), ("green.png", 1));
        let mut read = job.read().unwrap();
        assign(&mut s);
        let now = || vectorcraft_engine::cmd::fileio::ImagePolicies::of(&s.doc().unwrap().doc);
        assert_eq!(read.follows(&now()), assigned.is_none());
        if assigned.is_some() {
            let shown = read.shown_in(s.doc().unwrap());
            read = read.with_shown(now(), shown).unwrap();
            assert!(read.follows(&now()));
        }
        s.hand_in_embed(Some(read));
        assert_eq!(exec(&mut s, "links.embed", json!({"ids": ids}))["embedded"], json!(ids));
        let (own, want) = (only_image(&s), only_image(&at_once));
        assert!(own.0.bytes.as_slice() == want.0.bytes.as_slice(), "{assigned:?}");
        assert!(own.2 == want.2 && own.2.is_some() == assigned.is_some(), "{assigned:?}");
    }
}

/// The file [`Session::prepare_relink`] read ahead is the one `links.relink` points its image at, shown
/// as the command shows it at once. A hand-off decoded with older settings is used after it is decoded
/// again with the current settings. Otherwise the command reads the file itself.
#[test]
fn a_file_read_ahead_of_a_relink_follows_the_color_settings_in_force() {
    if !in_own_process("color_settings::a_file_read_ahead_of_a_relink_follows_the_color_settings_in_force") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::ImagePolicies;
    let _g = settings();
    let dir = fresh_dir("relink-ahead");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let (first, second) = (dir.join("first.png"), dir.join("magenta.tif"));
    std::fs::write(&first, untagged_green_png()).unwrap();
    for (read_with, then) in [("preserveEmbedded", "preserveEmbedded"), ("preserveEmbedded", "off"), ("off", "convert")] {
        let relinked = |ahead: bool, again: bool| {
            std::fs::write(&second, magenta_cmyk_tiff(Some(&icc))).unwrap();
            let mut s = session();
            exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": read_with}));
            exec(&mut s, "file.place", json!({"path": first}));
            let p = json!({"ids": [image_nodes(&s)[0].id.0], "path": second});
            let read = ahead.then(|| s.prepare_relink(std::slice::from_ref(&p)).unwrap().read().unwrap());
            exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": then}));
            let now = ImagePolicies::of(&s.doc().unwrap().doc);
            let read = read.map(|read| {
                assert_eq!(read.follows(&now), read_with == then, "{read_with}, then {then}");
                if again { read.with_policies(now).unwrap() } else { read }
            });
            if again {
                std::fs::write(&second, b"no picture").unwrap();
            }
            s.hand_in_relink(read);
            let r = exec(&mut s, "links.relink", p);
            assert_eq!(r["relinked"].as_array().map(Vec::len), Some(1), "{r}");
            (shown_through_own(&s), drawn_image(&s), only_image(&s).0.cmyk_icc_profile())
        };
        let at_once = relinked(false, false);
        assert_eq!((&at_once.0, at_once.2.as_deref()), (&vec![then != "off"], Some(&*icc)));
        assert_eq!(relinked(true, false), at_once, "{read_with}, then {then}");
        assert_eq!(relinked(true, true), at_once, "{read_with}, then {then}, read again");
    }
}

#[test]
fn a_relink_redecodes_the_original_bytes_after_color_settings_change() {
    if !in_own_process("color_settings::a_relink_redecodes_the_original_bytes_after_color_settings_change") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::ImagePolicies;
    let _g = settings();
    let dir = fresh_dir("relink-ahead-policy-bytes");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let (first, second) = (dir.join("first.png"), dir.join("magenta.tif"));
    std::fs::write(&first, untagged_green_png()).unwrap();
    for remove in [false, true] {
        std::fs::write(&second, magenta_cmyk_tiff(Some(&icc))).unwrap();
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "off"}));
        exec(&mut s, "file.place", json!({"path": first}));
        let id = image_nodes(&s)[0].id.0;
        let call = json!({"ids": [id], "path": second});
        let read = s.prepare_relink(std::slice::from_ref(&call)).unwrap().read().unwrap();
        exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "preserveEmbedded"}));
        let now = ImagePolicies::of(&s.doc().unwrap().doc);
        assert!(!read.follows(&now));
        if remove {
            std::fs::remove_file(&second).unwrap();
        } else {
            std::fs::write(&second, magenta_cmyk_tiff(None)).unwrap();
        }
        s.hand_in_relink(Some(read.with_policies(now).unwrap()));
        assert_eq!(exec(&mut s, "links.relink", call)["relinked"], json!([id]));
        assert_eq!(shown_through_own(&s), vec![true]);
        assert_eq!(only_image(&s).0.cmyk_icc_profile().as_deref(), Some(&*icc));
    }
}

/// Under policies that change no image, [`Session::prepare_embed`] still reads the file of an image that
/// shows its saved preview. The image is embedded with the file's bytes, and the file is gone by then.
#[test]
fn a_file_is_read_ahead_for_an_embed_that_converts_nothing() {
    if !in_own_process("color_settings::a_file_is_read_ahead_for_an_embed_that_converts_nothing") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-preview-kept");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let (path, document) = (dir.join("green.png"), dir.join("linked.vectorcraft"));
    // Larger than a preview, so that the document saves one.
    let png = tagged_png(&image::RgbImage::from_pixel(300, 20, image::Rgb(GREEN)).into(), &icc);
    std::fs::write(&path, &png).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "preserveEmbedded", "cmykPolicy": "preserveEmbedded"}));
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    exec(&mut s, "file.saveAs", json!({"path": document.to_str().unwrap()}));
    std::fs::remove_file(&path).unwrap();

    let mut s = session();
    exec(&mut s, "document.open", json!({"path": document.to_str().unwrap()}));
    assert!(only_image(&s).0.is_proxy(), "the file is missing");
    let id = image_nodes(&s)[0].id;
    std::fs::write(&path, &png).unwrap();
    let job = s.prepare_embed(&json!({"ids": [id.0]})).unwrap();
    assert!(!job.converts());
    let read = job.read().unwrap();
    std::fs::remove_file(&path).unwrap();
    s.hand_in_embed(Some(read));
    let r = exec(&mut s, "links.embed", json!({"ids": [id.0]}));
    assert_eq!((&r["embedded"], &r["missing"]), (&json!([id.0]), &json!([])));
    assert!(only_image(&s).0.bytes.as_slice() == png.as_slice(), "the file's bytes");
}

/// An image that shows its saved preview is embedded with what [`Session::prepare_embed`] read of its
/// file: the file is gone by then.
#[test]
fn a_file_read_ahead_is_not_read_again_when_its_image_is_embedded() {
    if !in_own_process("color_settings::a_file_read_ahead_is_not_read_again_when_its_image_is_embedded") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-preview");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let (path, document) = (dir.join("green.png"), dir.join("linked.vectorcraft"));
    // Larger than a preview, so that the document saves one.
    let png = tagged_png(&image::RgbImage::from_pixel(300, 20, image::Rgb(GREEN)).into(), &icc);
    std::fs::write(&path, &png).unwrap();
    let mut s = session();
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    exec(&mut s, "file.saveAs", json!({"path": document.to_str().unwrap()}));
    std::fs::remove_file(&path).unwrap();

    let mut s = session();
    exec(&mut s, "document.open", json!({"path": document.to_str().unwrap()}));
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    assert!(only_image(&s).0.is_proxy(), "the file is missing");
    let id = image_nodes(&s)[0].id;
    std::fs::write(&path, &png).unwrap();
    let read = s.prepare_embed(&json!({"ids": [id.0]})).unwrap().read().unwrap();
    std::fs::remove_file(&path).unwrap();
    s.hand_in_embed(Some(read));
    let r = exec(&mut s, "links.embed", json!({"ids": [id.0]}));
    assert_eq!((&r["embedded"], &r["missing"]), (&json!([id.0]), &json!([])));
    let (_, pixels, kept) = only_image(&s);
    assert_eq!((pixels.width(), kept), (300, None), "the file's pixels, converted");
    let own = green_through(&icc, &cms::working());
    for px in end_pixels(&pixels) {
        assert!(near_rgb(px, own), "{px:?}, not {own:?}");
    }
}

/// Two linked files with the same pixels, one without a profile and one with a damaged profile that
/// reading it leaves out, are stored as the same image. Embed Image says that the damaged profile
/// can't be used, whichever file it reads first, and as many times when they were read ahead.
#[test]
fn embedding_files_of_the_same_pixels_reports_the_unusable_profile_of_one() {
    if !in_own_process("color_settings::embedding_files_of_the_same_pixels_reports_the_unusable_profile_of_one") {
        return;
    }
    use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
    let _g = settings();
    let dir = fresh_dir("policy-embed-same-pixels");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let document = dir.join("linked.vectorcraft");
    // Larger than a preview, so that the document saves one.
    let data = GREEN.repeat(300 * 20);
    let image = Image { width: 300, height: 20, data: &data, photometric: Photometric::Rgb, samples: 3, bits: 8, alpha: false };
    let plain = write(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None }).unwrap();
    let damaged = green_tiff_of((300, 20), 72.0, &[7; 200]);
    let paths = [dir.join("a.tif"), dir.join("b.tif")];
    for files in [[&plain, &damaged], [&damaged, &plain]] {
        let write_files = || paths.iter().zip(files).for_each(|(path, bytes)| std::fs::write(path, bytes).unwrap());
        write_files();
        let mut s = session();
        for path in &paths {
            exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
        }
        assert_eq!(s.doc().unwrap().doc.images.len(), 1, "both files are stored as one image");
        exec(&mut s, "file.saveAs", json!({"path": document.to_str().unwrap()}));
        for ahead in [false, true] {
            paths.iter().for_each(|path| std::fs::remove_file(path).unwrap());
            let mut s = session();
            exec(&mut s, "document.open", json!({"path": document.to_str().unwrap()}));
            exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
            write_files();
            let of = json!({"ids": image_nodes(&s).iter().map(|n| n.id.0).collect::<Vec<_>>()});
            if ahead {
                let read = s.prepare_embed(&of).unwrap().read().unwrap();
                s.hand_in_embed(Some(read));
            }
            let r = exec(&mut s, "links.embed", of);
            assert_eq!(r["embedded"].as_array().unwrap().len(), 2, "ahead: {ahead}");
            let warnings = r["warnings"].as_array().map_or(&[][..], Vec::as_slice);
            assert_eq!(warnings.len(), 1, "ahead: {ahead}: {warnings:?}");
            assert!(warnings[0].as_str().unwrap().contains("isn't a profile of RGB colors"), "ahead: {ahead}: {warnings:?}");
        }
    }
}

/// An image read of its file for an embed while its preview shows is converted ahead again once Update
/// Links stores it: the PNG stored holds whole pixels a meter, so its resolution isn't the file's. What
/// the document no longer shows is dropped each time.
#[test]
fn a_previewed_image_updated_before_its_embed_is_converted_ahead_as_stored() {
    if !in_own_process("color_settings::a_previewed_image_updated_before_its_embed_is_converted_ahead_as_stored") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-updated");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (path, document) = (dir.join("green.tif"), dir.join("linked.vectorcraft"));
    // Larger than a preview, so that the document saves one.
    let tiff = green_tiff_of((300, 20), 99.5, &cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap());
    std::fs::write(&path, &tiff).unwrap();
    let mut s = session();
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    exec(&mut s, "file.saveAs", json!({"path": document.to_str().unwrap()}));
    std::fs::remove_file(&path).unwrap();

    let mut s = session();
    exec(&mut s, "document.open", json!({"path": document.to_str().unwrap()}));
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    assert!(only_image(&s).0.is_proxy(), "the file is missing");
    let id = image_nodes(&s)[0].id.0;
    std::fs::write(&path, &tiff).unwrap();
    let read = s.prepare_embed(&json!({"ids": [id]})).unwrap().read().unwrap();
    let preview = read.shown_in(s.doc().unwrap());
    assert!(read.covers(&preview), "the preview still shows");
    exec(&mut s, "links.update", json!({"ids": [id]}));
    let as_shown = |read: vectorcraft_engine::cmd::links::EmbedRead, s: &Session| {
        let st = s.doc().unwrap();
        let shown = read.shown_in(st);
        assert!(!read.covers(&shown), "the image as the document stores it is not read yet");
        read.with_shown(vectorcraft_engine::cmd::fileio::ImagePolicies::of(&st.doc), shown).unwrap()
    };
    let read = as_shown(read, &s);
    let first = read.shown_in(s.doc().unwrap());
    assert!(read.covers(&first), "converted once");
    assert!(!read.covers(&preview), "the file read for the preview is dropped");

    let other = green_tiff_of((300, 24), 99.5, &cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap());
    std::fs::write(&path, &other).unwrap();
    exec(&mut s, "links.update", json!({"ids": [id]}));
    let read = as_shown(read, &s);
    assert!(read.covers(&read.shown_in(s.doc().unwrap())), "the changed file's image is converted");
    assert!(!read.covers(&first), "the image it replaced is dropped");
}

/// An image that shows its preview again, since Update Links was undone while an embed of it waited, has
/// its file read ahead then: the file is gone when the image is embedded. A file that can't be read does
/// not make the images wait for it, and is tried again when they are made again. The embed doesn't read
/// it, even when it can be read by then.
#[test]
fn an_image_whose_preview_shows_again_before_its_embed_is_read_ahead() {
    if !in_own_process("color_settings::an_image_whose_preview_shows_again_before_its_embed_is_read_ahead") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-undone");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let (path, document) = (dir.join("green.tif"), dir.join("linked.vectorcraft"));
    // Larger than a preview, so that the document saves one.
    let tiff = green_tiff_of((300, 20), 99.5, &icc);
    std::fs::write(&path, &tiff).unwrap();
    let mut s = session();
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    exec(&mut s, "file.saveAs", json!({"path": document.to_str().unwrap()}));
    std::fs::remove_file(&path).unwrap();

    for (readable, returns) in [(true, false), (false, false), (false, true)] {
        let mut s = session();
        exec(&mut s, "document.open", json!({"path": document.to_str().unwrap()}));
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
        let id = image_nodes(&s)[0].id.0;
        std::fs::write(&path, &tiff).unwrap();
        exec(&mut s, "links.update", json!({"ids": [id]}));
        assert!(!only_image(&s).0.is_proxy(), "the file's pixels");
        let read = s.prepare_embed(&json!({"ids": [id]})).unwrap().read().unwrap();
        exec(&mut s, "edit.undo", json!({}));
        assert!(only_image(&s).0.is_proxy(), "the preview shows again");
        let shown = read.shown_in(s.doc().unwrap());
        assert!(!read.covers(&shown), "its file is not read yet");
        if !readable {
            std::fs::remove_file(&path).unwrap();
        }
        let now = || vectorcraft_engine::cmd::fileio::ImagePolicies::of(&s.doc().unwrap().doc);
        let mut read = read.with_shown(now(), shown).unwrap();
        assert!(read.covers(&read.shown_in(s.doc().unwrap())), "readable: {readable}: looked for once");
        if returns {
            std::fs::write(&path, &tiff).unwrap();
            let shown = read.shown_in(s.doc().unwrap());
            read = read.with_shown(now(), shown).unwrap();
        }
        let ahead = readable || returns;
        if ahead {
            std::fs::remove_file(&path).unwrap();
        } else {
            std::fs::write(&path, &tiff).unwrap();
        }
        s.hand_in_embed(Some(read));
        let r = exec(&mut s, "links.embed", json!({"ids": [id]}));
        let (embedded, missing) = if ahead { (json!([id]), json!([])) } else { (json!([]), json!([id])) };
        assert_eq!((&r["embedded"], &r["missing"]), (&embedded, &missing), "readable: {readable}, returns: {returns}");
        if !ahead {
            assert!(only_image(&s).0.is_proxy(), "the preview still shows");
            // Nothing is read ahead of an embed given now.
            assert_eq!(exec(&mut s, "links.embed", json!({"ids": [id]}))["embedded"], json!([id]));
            // The next document opens with its preview.
            std::fs::remove_file(&path).unwrap();
        }
        let (_, pixels, kept) = only_image(&s);
        assert_eq!((pixels.width(), kept), (300, None), "the file's pixels, converted");
    }
}

/// A file that couldn't be read for an embed is looked for again ahead of it once the document is saved
/// in another folder, where a file of its name is.
#[test]
fn a_file_beside_the_document_saved_elsewhere_is_read_ahead_of_its_embed() {
    if !in_own_process("color_settings::a_file_beside_the_document_saved_elsewhere_is_read_ahead_of_its_embed") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-saved-elsewhere");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let other = dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let (path, document) = (dir.join("green.tif"), dir.join("linked.vectorcraft"));
    // Larger than a preview, so that the document saves one.
    let tiff = green_tiff_of((300, 20), 99.5, &cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap());
    std::fs::write(&path, &tiff).unwrap();
    let mut s = session();
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    exec(&mut s, "file.saveAs", json!({"path": document.to_str().unwrap()}));
    std::fs::remove_file(&path).unwrap();

    let mut s = session();
    exec(&mut s, "document.open", json!({"path": document.to_str().unwrap()}));
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    assert!(only_image(&s).0.is_proxy(), "the file is missing");
    let id = image_nodes(&s)[0].id.0;
    let read = s.prepare_embed(&json!({"ids": [id]})).unwrap().read().unwrap();
    assert!(read.covers(&read.shown_in(s.doc().unwrap())), "looked for once");

    std::fs::write(other.join("green.tif"), &tiff).unwrap();
    exec(&mut s, "file.saveAs", json!({"path": other.join("linked.vectorcraft").to_str().unwrap()}));
    let shown = read.shown_in(s.doc().unwrap());
    assert!(!read.covers(&shown), "looked for beside the document again");
    let read = read.with_shown(vectorcraft_engine::cmd::fileio::ImagePolicies::of(&s.doc().unwrap().doc), shown).unwrap();
    assert!(read.covers(&read.shown_in(s.doc().unwrap())), "read once");
    std::fs::remove_file(other.join("green.tif")).unwrap();
    s.hand_in_embed(Some(read));
    let r = exec(&mut s, "links.embed", json!({"ids": [id]}));
    assert_eq!((&r["embedded"], &r["missing"]), (&json!([id]), &json!([])));
}

/// An image waiting to be embedded is no longer linked to its file once it is relinked: to a file of
/// another folder, name or content, or to the same path after the file there changed. It is again
/// once the relink is undone.
#[test]
fn a_relinked_image_is_not_the_link_an_embed_was_given_for() {
    if !in_own_process("color_settings::a_relinked_image_is_not_the_link_an_embed_was_given_for") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-relinked");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let (green, other) = (green_png(&icc), tagged_png(&image::RgbImage::from_pixel(9, 9, image::Rgb([9, 9, 9])).into(), &icc));
    let write = |folder: &str, name: &str, bytes: &[u8]| {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join(name), bytes).unwrap();
        dir.join(folder).join(name).to_str().unwrap().to_owned()
    };
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": write("first", "green.png", &green)}));
    let id = image_nodes(&s)[0].id;
    let job = s.prepare_embed(&json!({"ids": [id.0]})).unwrap();
    assert_eq!(s.still_linked(job.links()), [id.0]);
    for (folder, name, bytes) in
        [("second", "green.png", &green), ("first", "copy.png", &green), ("edited", "green.png", &other), ("first", "green.png", &other)]
    {
        exec(&mut s, "links.relink", json!({"ids": [id.0], "path": write(folder, name, bytes)}));
        assert!(s.still_linked(job.links()).is_empty(), "relinked to {folder}/{name}");
        // Update Link reads the file of the new link again, which is not the one the embed was given for.
        write(folder, name, &tagged_png(&image::RgbImage::from_pixel(8, 7, image::Rgb([90, 9, 9])).into(), &icc));
        assert_eq!(exec(&mut s, "links.update", json!({"ids": [id.0]}))["updated"], json!([id.0]));
        assert!(s.still_linked(job.links()).is_empty(), "relinked to {folder}/{name} and updated");
        exec(&mut s, "edit.undo", json!({}));
        exec(&mut s, "edit.undo", json!({}));
        assert_eq!(s.still_linked(job.links()), [id.0], "the relink to {folder}/{name} is undone");
    }
}

/// A relink back to the file an embed was given for is a new link, unlike the undo of the relink
/// before it: to the first file after a relink to another one, and to the same path with the content
/// it had before Update Link read other content. So is the same file placed again after the first
/// placement was undone, also when the new image takes the id of the old one.
#[test]
fn a_link_made_again_is_not_the_link_an_embed_was_given_for() {
    if !in_own_process("color_settings::a_link_made_again_is_not_the_link_an_embed_was_given_for") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-made-again");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let (green, other) = (green_png(&icc), tagged_png(&image::RgbImage::from_pixel(9, 9, image::Rgb([9, 9, 9])).into(), &icc));
    let write = |name: &str, bytes: &[u8]| {
        std::fs::write(dir.join(name), bytes).unwrap();
        dir.join(name).to_str().unwrap().to_owned()
    };
    let (path, copy) = (write("green.png", &green), write("copy.png", &green));
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": path}));
    let id = image_nodes(&s)[0].id;
    let of = json!({"ids": [id.0]});
    let job = s.prepare_embed(&of).unwrap();

    exec(&mut s, "links.relink", json!({"ids": [id.0], "path": copy}));
    exec(&mut s, "links.relink", json!({"ids": [id.0], "path": path}));
    assert!(s.still_linked(job.links()).is_empty(), "relinked to the first file");
    exec(&mut s, "edit.undo", json!({}));
    exec(&mut s, "edit.undo", json!({}));
    assert_eq!(s.still_linked(job.links()), [id.0], "the relinks are undone");

    write("green.png", &other);
    assert_eq!(exec(&mut s, "links.update", of.clone())["updated"], json!([id.0]));
    write("green.png", &green);
    exec(&mut s, "links.relink", json!({"ids": [id.0], "path": path}));
    assert!(s.still_linked(job.links()).is_empty(), "relinked to the first content");
    exec(&mut s, "edit.undo", json!({}));
    assert_eq!(s.still_linked(job.links()), [id.0], "updated");

    exec(&mut s, "edit.undo", json!({}));
    exec(&mut s, "edit.undo", json!({}));
    assert!(image_nodes(&s).is_empty() && s.still_linked(job.links()).is_empty(), "the placement is undone");
    exec(&mut s, "file.place", json!({"path": path}));
    assert_eq!(image_nodes(&s)[0].id, id);
    assert!(s.still_linked(job.links()).is_empty(), "placed again");
}

/// A copy of a linked image has a link of its own: a copy made again after the first one was undone
/// takes its id, and is not the one an embed was given for. The image copied keeps its link.
#[test]
fn a_copy_made_again_is_not_the_link_an_embed_was_given_for() {
    if !in_own_process("color_settings::a_copy_made_again_is_not_the_link_an_embed_was_given_for") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-copied-again");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let path = dir.join("green.png");
    std::fs::write(&path, green_png(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap())).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    let first = image_nodes(&s)[0].id;
    let of_first = s.prepare_embed(&json!({"ids": [first.0]})).unwrap();
    select(&mut s, &[first]);
    exec(&mut s, "edit.copy", json!({}));
    for command in ["edit.paste", "edit.pasteInFront", "edit.duplicate"] {
        select(&mut s, &[first]);
        let copied = exec(&mut s, command, json!({}))["ids"].clone();
        let job = s.prepare_embed(&json!({"ids": copied})).unwrap();
        assert_eq!(json!(s.still_linked(job.links())), copied, "{command}");

        exec(&mut s, "edit.undo", json!({}));
        assert!(s.still_linked(job.links()).is_empty(), "{command}: undone");
        select(&mut s, &[first]);
        assert_eq!(exec(&mut s, command, json!({}))["ids"], copied, "{command}: the id is used again");
        assert!(s.still_linked(job.links()).is_empty(), "{command}: made again");
        assert_eq!(s.still_linked(of_first.links()), [first.0], "{command}: the image copied");
        exec(&mut s, "edit.undo", json!({}));
    }
}

/// A patch that gives a linked image another file makes a new link, and one that changes something else
/// of the image keeps the link it had. Both hold for a placed image and for a copy of one.
#[test]
fn a_patch_makes_a_new_link_when_it_gives_another_file() {
    if !in_own_process("color_settings::a_patch_makes_a_new_link_when_it_gives_another_file") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-patched");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let path = dir.join("green.png");
    std::fs::write(&path, green_png(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap())).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    let placed = image_nodes(&s)[0].id;
    select(&mut s, &[placed]);
    let copy = exec(&mut s, "edit.duplicate", json!({}))["ids"][0].as_u64().unwrap();
    let replace = |s: &mut Session, node: &serde_json::Value| {
        let mut patch = exec(s, "document.inspect", json!({}));
        let base = json!({"uid": patch["uid"].take(), "revision": patch["revision"].take(), "identity": patch["identity"].take(), "replace": [node]});
        exec(s, "document.patch", base);
    };
    for id in [placed.0, copy] {
        let job = s.prepare_embed(&json!({"ids": [id]})).unwrap();
        let mut node = exec(&mut s, "document.node", json!({"id": id}));
        node["name"] = json!("Photo");
        replace(&mut s, &node);
        assert_eq!(s.still_linked(job.links()), [id], "renamed");
        node["kind"]["link"]["path"] = json!(dir.join("other.png").to_str().unwrap());
        replace(&mut s, &node);
        assert!(s.still_linked(job.links()).is_empty(), "another file");
        exec(&mut s, "edit.undo", json!({}));
        assert_eq!(s.still_linked(job.links()), [id], "undone");
    }
}

/// A patch keeps the links of what it does not change: an object's new mask art that comes with the id
/// of a linked image leaves the image its link, and an image that a patch beneath an interaction puts in
/// has one link, also after the interaction is canceled.
#[test]
fn a_patch_keeps_the_links_of_what_it_does_not_change() {
    if !in_own_process("color_settings::a_patch_keeps_the_links_of_what_it_does_not_change") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-patched-beside");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let path = dir.join("green.png");
    std::fs::write(&path, green_png(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap())).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    let below = rect(&mut s, 100.0, 100.0, 20.0, 20.0);
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    let placed = image_nodes(&s)[0].id;
    let layer = s.doc().unwrap().doc.layers[0].id;
    let patch = |s: &mut Session, mut params: serde_json::Value| {
        let base = exec(s, "document.inspect", json!({}));
        for key in ["uid", "revision", "identity"] {
            params[key] = base[key].clone();
        }
        exec(s, "document.patch", params)
    };
    let image = exec(&mut s, "document.node", json!({"id": placed.0}));

    let job = s.prepare_embed(&json!({"ids": [placed.0]})).unwrap();
    let (mut masked, mut art) = (exec(&mut s, "document.node", json!({"id": below.0})), image.clone());
    art["kind"]["link"]["path"] = json!(dir.join("other.png").to_str().unwrap());
    masked["mask"] = json!({"art": art});
    patch(&mut s, json!({"replace": [masked]}));
    let mask_art = s.doc().unwrap().doc.node(below).unwrap().extras().mask.as_ref().unwrap().art.id;
    assert_ne!(mask_art, placed, "the mask art has an id of its own");
    assert_eq!(s.still_linked(job.links()), [placed.0], "the image beside it");

    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [below.0], "dx": 5, "dy": 0})).unwrap();
    let new = patch(&mut s, json!({"insert": [{"parent": layer.0, "node": image}]}))["ids"][0].clone();
    let job = s.prepare_embed(&json!({"ids": [new]})).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(json!(s.still_linked(job.links())), json!([new]), "the interaction is canceled");

    // Mask art sent with the id of a copy that only the interaction's preview holds.
    s.begin_interaction("Duplicate").unwrap();
    let copy = s.preview("edit.duplicate", &json!({"ids": [placed.0]})).unwrap()["ids"][0].clone();
    let job = s.prepare_embed(&json!({"ids": [copy]})).unwrap();
    let mut masked = exec(&mut s, "document.node", json!({"id": below.0}));
    masked["mask"]["art"]["id"] = copy.clone();
    masked["mask"]["art"]["kind"]["link"]["path"] = json!(dir.join("third.png").to_str().unwrap());
    patch(&mut s, json!({"replace": [masked]}));
    assert_eq!(json!(s.still_linked(job.links())), json!([copy]), "the copy in the preview");
    s.cancel_interaction().unwrap();
}

/// The link of an image in a document read from a file is told by that file: Update Link keeps it, a
/// relink to another file and back makes a new one, and undo brings the first one back. So it is for an
/// image in a stored brush's art.
#[test]
fn a_link_read_from_a_document_is_told_from_the_ones_made_later() {
    if !in_own_process("color_settings::a_link_read_from_a_document_is_told_from_the_ones_made_later") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-read");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let green = green_png(&icc);
    let grey = tagged_png(&image::RgbImage::from_pixel(9, 9, image::Rgb([9, 9, 9])).into(), &icc);
    let file = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    std::fs::write(file("green.png"), &green).unwrap();
    std::fs::write(file("copy.png"), &green).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": file("green.png")}));
    let id = image_nodes(&s)[0].id;
    exec(&mut s, "brush.new", json!({"type": "scatter", "name": "Speck", "ids": [id.0]}));
    exec(&mut s, "file.saveAs", json!({"path": file("read.vectorcraft")}));
    exec(&mut s, "document.open", json!({"path": file("read.vectorcraft")}));
    let rows = exec(&mut s, "links.list", json!({}));
    let ids: Vec<u64> = rows["links"].as_array().unwrap().iter().map(|r| r["id"].as_u64().unwrap()).collect();
    assert_eq!(ids.len(), 2, "the image in the layers and the one in the brush: {rows}");
    for of in ids {
        let one = json!({"ids": [of]});
        std::fs::write(file("green.png"), &green).unwrap();
        let job = s.prepare_embed(&one).unwrap();
        assert_eq!(s.still_linked(job.links()), [of]);

        std::fs::write(file("green.png"), &grey).unwrap();
        assert_eq!(exec(&mut s, "links.update", one.clone())["updated"], json!([of]));
        assert_eq!(s.still_linked(job.links()), [of], "updated");
        exec(&mut s, "edit.undo", json!({}));
        std::fs::write(file("green.png"), &green).unwrap();
        for name in ["copy.png", "green.png"] {
            exec(&mut s, "links.relink", json!({"ids": [of], "path": file(name)}));
            assert!(s.still_linked(job.links()).is_empty(), "relinked to {name}");
        }
        exec(&mut s, "edit.undo", json!({}));
        exec(&mut s, "edit.undo", json!({}));
        assert_eq!(s.still_linked(job.links()), [of], "the relinks are undone");
    }
}

/// Two images of different files that a document gets under one id, the second after the first was
/// undone, have different links, although no command linked either.
#[test]
fn images_of_different_files_under_one_id_have_different_links() {
    if !in_own_process("color_settings::images_of_different_files_under_one_id_have_different_links") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-one-id");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let path = dir.join("first.png");
    std::fs::write(&path, green_png(&icc)).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    let first = image_nodes(&s)[0].clone();
    let mut second = first.clone();
    if let vectorcraft_doc::NodeKind::Image(im) = &mut second.kind {
        im.link.as_mut().unwrap().path = dir.join("second.png").to_str().unwrap().to_owned();
    }
    let doc = |s: &mut Session, node: vectorcraft_doc::Node| {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.link_given = Default::default();
        let id = node.id;
        *doc.node_mut(id).unwrap() = node;
    };
    doc(&mut s, first.clone());
    let job = s.prepare_embed(&json!({"ids": [first.id.0]})).unwrap();
    assert_eq!(s.still_linked(job.links()), [first.id.0]);
    doc(&mut s, second);
    assert!(s.still_linked(job.links()).is_empty(), "the image of the second file");
    doc(&mut s, first.clone());
    assert_eq!(s.still_linked(job.links()), [first.id.0], "the image of the first file");
}

/// The images that Update Link gives other content after they were converted ahead are left to make,
/// until they are made too, and so is the first content once Update Link is undone.
#[test]
fn an_image_updated_after_it_was_converted_ahead_is_left_to_make() {
    if !in_own_process("color_settings::an_image_updated_after_it_was_converted_ahead_is_left_to_make") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-left");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let path = dir.join("green.png");
    std::fs::write(&path, green_png(&icc)).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    let of = json!({"ids": [image_nodes(&s)[0].id.0]});
    let read = s.prepare_embed(&of).unwrap().read().unwrap();
    let made = |read: &vectorcraft_engine::cmd::links::EmbedRead, s: &Session| read.covers(&read.shown_in(s.doc().unwrap()));
    let as_shown = |read: vectorcraft_engine::cmd::links::EmbedRead, s: &Session| {
        let st = s.doc().unwrap();
        let shown = read.shown_in(st);
        read.with_shown(vectorcraft_engine::cmd::fileio::ImagePolicies::of(&st.doc), shown).unwrap()
    };
    assert!(made(&read, &s));

    std::fs::write(&path, tagged_png(&image::RgbImage::from_pixel(9, 9, image::Rgb(GREEN)).into(), &icc)).unwrap();
    exec(&mut s, "links.update", of.clone());
    assert!(!made(&read, &s), "the new content is left to make");
    let read = as_shown(read, &s);
    assert!(made(&read, &s), "made too");
    exec(&mut s, "edit.undo", json!({}));
    assert!(!made(&read, &s), "the first content was dropped, so it is left to make");
    let read = as_shown(read, &s);
    assert!(made(&read, &s), "the first content is made again");
    exec(&mut s, "edit.redo", json!({}));
    let read = as_shown(read, &s);
    s.hand_in_embed(Some(read));
    exec(&mut s, "links.embed", of);
    let (_, pixels, kept) = only_image(&s);
    assert_eq!((pixels.width(), kept), (9, None), "the new content, converted");
}

/// An image waiting to be embedded is still linked to its file after Update Link read the file again:
/// where it changed, and where it was found moved, also when it changed there. So it is after
/// Update Link is undone and redone.
#[test]
fn an_updated_image_is_still_the_link_an_embed_was_given_for() {
    if !in_own_process("color_settings::an_updated_image_is_still_the_link_an_embed_was_given_for") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-updated");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let (green, other) = (green_png(&icc), tagged_png(&image::RgbImage::from_pixel(9, 9, image::Rgb([9, 9, 9])).into(), &icc));
    for (tag, moves, changes) in [("changed", false, true), ("moved", true, false), ("moved-and-changed", true, true)] {
        let folder = dir.join(tag);
        let (placed, moved) = (folder.join("Links").join("green.png"), folder.join("green.png"));
        std::fs::create_dir_all(folder.join("Links")).unwrap();
        std::fs::write(&placed, &green).unwrap();
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
        exec(&mut s, "file.place", json!({"path": placed.to_str().unwrap()}));
        exec(&mut s, "file.saveAs", json!({"path": folder.join("art.vectorcraft").to_str().unwrap()}));
        let id = image_nodes(&s)[0].id;
        let link = |s: &Session| match &image_nodes(s)[0].kind {
            vectorcraft_doc::NodeKind::Image(im) => im.link.clone().unwrap(),
            _ => panic!("an image"),
        };
        let first = link(&s);
        let job = s.prepare_embed(&json!({"ids": [id.0]})).unwrap();

        if moves {
            std::fs::rename(&placed, &moved).unwrap();
        }
        if changes {
            std::fs::write(if moves { &moved } else { &placed }, &other).unwrap();
        }
        assert_eq!(exec(&mut s, "links.update", json!({"ids": [id.0]}))["updated"], json!([id.0]), "{tag}");
        let now = link(&s);
        assert_eq!((now.path != first.path, now.hash != first.hash), (moves, changes), "{tag}: {first:?}, {now:?}");
        assert_eq!(s.still_linked(job.links()), [id.0], "{tag}: updated");
        exec(&mut s, "edit.undo", json!({}));
        assert_eq!(s.still_linked(job.links()), [id.0], "{tag}: undone");
        exec(&mut s, "edit.redo", json!({}));
        assert_eq!(s.still_linked(job.links()), [id.0], "{tag}: redone");
        // Update Link given before the images wait is undone and redone while they do.
        for (command, waits) in [("edit.undo", "updated"), ("edit.redo", "undone")] {
            let job = s.prepare_embed(&json!({"ids": [id.0]})).unwrap();
            exec(&mut s, command, json!({}));
            assert_eq!(s.still_linked(job.links()), [id.0], "{tag}: {command} after the embed of the {waits} link was given");
        }
    }
}

/// Undoing a batch that updated a link leaves the image waiting to be embedded linked to its file,
/// and redoing a step that updated a link and then relinked its image does not.
#[test]
fn an_update_undone_in_a_batch_is_told_from_a_relink_redone_in_a_group() {
    if !in_own_process("color_settings::an_update_undone_in_a_batch_is_told_from_a_relink_redone_in_a_group") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-steps");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let write = |name: &str, side: u32| {
        let path = dir.join(name);
        std::fs::write(&path, tagged_png(&image::RgbImage::from_pixel(side, side, image::Rgb([9, 9, 9])).into(), &icc)).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": write("placed.png", 9)}));
    let id = image_nodes(&s)[0].id;
    let update = json!({"ids": [id.0]});

    write("placed.png", 10);
    exec(&mut s, "command.batch", json!({"commands": [{"command": "links.update", "params": update.clone()}]}));
    let job = s.prepare_embed(&json!({"ids": [id.0]})).unwrap();
    exec(&mut s, "edit.undo", json!({}));
    assert_eq!(s.still_linked(job.links()), [id.0], "the batch is undone");

    write("placed.png", 11);
    exec(&mut s, "edit.undoGroup.begin", json!({}));
    exec(&mut s, "links.update", update);
    exec(&mut s, "links.relink", json!({"ids": [id.0], "path": write("other.png", 12)}));
    exec(&mut s, "edit.undoGroup.end", json!({}));
    exec(&mut s, "edit.undo", json!({}));
    let job = s.prepare_embed(&json!({"ids": [id.0]})).unwrap();
    assert_eq!(s.still_linked(job.links()), [id.0], "the group is undone");
    exec(&mut s, "edit.redo", json!({}));
    assert!(s.still_linked(job.links()).is_empty(), "the group is redone");
}

/// An image waiting to be embedded is still linked to its file when a data set gives it the path it
/// has, spelled another way, and the file changed, and not when the data set gives it another path.
#[test]
fn a_data_set_with_the_path_of_an_image_keeps_the_link_an_embed_was_given_for() {
    if !in_own_process("color_settings::a_data_set_with_the_path_of_an_image_keeps_the_link_an_embed_was_given_for") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-data-set");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let green = green_png(&icc);
    let (path, copy) = (dir.join("green.png"), dir.join("copy.png"));
    std::fs::write(&path, &green).unwrap();
    std::fs::write(&copy, &green).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": dir.join(".").join("green.png").to_str().unwrap()}));
    let id = image_nodes(&s)[0].id;
    exec(&mut s, "variable.define", json!({"name": "Photo", "kind": "image"}));
    exec(&mut s, "variable.bind", json!({"variable": "Photo", "ids": [id.0]}));
    for (name, path) in [("Same", &path), ("Other", &copy)] {
        exec(&mut s, "dataset.new", json!({"name": name, "values": {"Photo": path.to_str().unwrap()}}));
    }
    let job = s.prepare_embed(&json!({"ids": [id.0]})).unwrap();
    let hash = |s: &Session| match &image_nodes(s)[0].kind {
        vectorcraft_doc::NodeKind::Image(im) => im.link.as_ref().unwrap().hash.clone(),
        _ => panic!("an image"),
    };
    let first = hash(&s);

    std::fs::write(&path, tagged_png(&image::RgbImage::from_pixel(9, 9, image::Rgb([9, 9, 9])).into(), &icc)).unwrap();
    assert_eq!(exec(&mut s, "dataset.select", json!({"name": "Same"}))["applied"], 1);
    assert_ne!(hash(&s), first, "the file is read again");
    assert_eq!(s.still_linked(job.links()), [id.0], "the same path");
    assert_eq!(exec(&mut s, "dataset.select", json!({"name": "Other"}))["applied"], 1);
    assert!(s.still_linked(job.links()).is_empty(), "another path");
    assert_eq!(exec(&mut s, "dataset.select", json!({"name": "Same"}))["applied"], 1);
    assert!(s.still_linked(job.links()).is_empty(), "the first path after another one");

    // The link before the data set counts, not the one that another variable of the image gave.
    exec(&mut s, "variable.define", json!({"name": "After", "kind": "image"}));
    exec(&mut s, "variable.bind", json!({"variable": "After", "ids": [id.0]}));
    let both = json!({"Photo": copy.to_str().unwrap(), "After": path.to_str().unwrap()});
    exec(&mut s, "dataset.new", json!({"name": "Both", "values": both}));
    let job = s.prepare_embed(&json!({"ids": [id.0]})).unwrap();
    exec(&mut s, "dataset.select", json!({"name": "Both"}));
    assert_eq!(s.still_linked(job.links()), [id.0], "the path it had is the last one given");
}

/// An image waiting to be embedded whose link has no hash of its file, as links once had none, is
/// still linked to its file when it is relinked to that file unchanged, and not once the file changed.
#[test]
fn a_link_without_a_hash_is_told_by_its_content() {
    if !in_own_process("color_settings::a_link_without_a_hash_is_told_by_its_content") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-no-hash");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let path = dir.join("green.png");
    std::fs::write(&path, green_png(&icc)).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    let id = image_nodes(&s)[0].id;
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).update_links(|link| link.hash = None);
    let job = s.prepare_embed(&json!({"ids": [id.0]})).unwrap();
    let relink = json!({"ids": [id.0], "path": path.to_str().unwrap()});
    exec(&mut s, "links.relink", relink.clone());
    assert_eq!(s.still_linked(job.links()), [id.0], "the same file");
    std::fs::write(&path, tagged_png(&image::RgbImage::from_pixel(9, 9, image::Rgb([9, 9, 9])).into(), &icc)).unwrap();
    exec(&mut s, "links.relink", relink);
    assert!(s.still_linked(job.links()).is_empty(), "the file changed");
}

/// An image the policies leave as it is goes with the others [`Session::prepare_embed`] reads, so it
/// is converted ahead too when its policy changes before the images are embedded.
#[test]
fn an_image_whose_policy_changes_later_is_converted_ahead_too() {
    if !in_own_process("color_settings::an_image_whose_policy_changes_later_is_converted_ahead_too") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-later");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (green, magenta) = (dir.join("green.png"), dir.join("magenta.tif"));
    std::fs::write(&green, green_png(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap())).unwrap();
    std::fs::write(&magenta, magenta_cmyk_tiff(Some(&cms::icc_bytes(cms::FOGRA52_CMYK).unwrap()))).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert", "cmykPolicy": "preserveEmbedded"}));
    for path in [&green, &magenta] {
        exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    }
    let ids: Vec<u64> = image_nodes(&s).iter().map(|n| n.id.0).collect();
    let job = s.prepare_embed(&json!({"ids": ids})).unwrap();
    assert_eq!((job.name(), job.ids()), ("2 images", ids.clone()));
    let read = job.read().unwrap();
    exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": "convert"}));
    let shown = read.shown_in(s.doc().unwrap());
    let read = read.with_shown(vectorcraft_engine::cmd::fileio::ImagePolicies::of(&s.doc().unwrap().doc), shown).unwrap();
    s.hand_in_embed(Some(read));
    assert_eq!(exec(&mut s, "links.embed", json!({"ids": ids}))["embedded"], json!(ids));
    let doc = &s.doc().unwrap().doc;
    for n in image_nodes(&s) {
        let vectorcraft_doc::NodeKind::Image(im) = &n.kind else { panic!("an image") };
        assert!(im.link.is_none() && doc.images[&im.key].cmyk_icc_profile().is_none(), "converted: {}", im.key);
    }
}

/// An image whose profile can't be used keeps its numbers when the policy converts colors, and the
/// reply says so: a damaged RGB profile, and an RGB profile in a CMYK file. Under Off it keeps them
/// too. RGB numbers are given the document's own RGB profile, as those of a file without one are.
#[test]
fn an_unusable_embedded_profile_is_reported_instead_of_converted() {
    if !in_own_process("color_settings::an_unusable_embedded_profile_is_reported_instead_of_converted") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let png = tagged_png(&image::RgbImage::from_pixel(4, 4, image::Rgb(GREEN)).into(), &[7; 200]);
    let tiff = magenta_cmyk_tiff(Some(&cms::icc_bytes(cms::SRGB).unwrap()));
    for (name, bytes, model) in [("damaged.png", &png, "RGB"), ("other.tif", &tiff, "CMYK")] {
        for policy in ["convert", "off"] {
            let mut s = session();
            exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": policy, "cmykPolicy": policy}));
            exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
            let r = exec(&mut s, "file.place", json!({"name": name, "dataBase64": b64(bytes)}));
            if model == "RGB" {
                let (_, pixels, kept) = only_image(&s);
                assert_eq!(kept.as_deref(), Some(&*cms::icc_bytes(cms::DISPLAY_P3).unwrap()), "{policy}");
                assert_eq!(end_pixels(&pixels), [GREEN.map(i32::from); 2], "{policy}");
            } else {
                assert_eq!(image_nodes(&s).len(), 1, "{policy}");
                let images: Vec<_> = s.doc().unwrap().doc.images.values().map(|blob| blob.bytes.as_slice()).collect();
                assert!(images == [bytes.as_slice()], "{policy}: kept as it is");
            }
            let warnings = r["warnings"].as_array().unwrap();
            assert_eq!(warnings.len(), usize::from(policy == "convert"), "{name}, {policy}: {warnings:?}");
            for warning in warnings {
                let expected = format!(
                    "the {model} profile the image embeds can't be used (it is damaged or isn't a profile of {model} colors), \
                     so its colors were not converted"
                );
                assert_eq!(warning.as_str(), Some(expected.as_str()), "{name}");
            }
        }
    }
}

/// An RGB TIFF of [`GREEN`] with the ICC profile `icc`.
fn green_tiff(icc: &[u8]) -> Vec<u8> {
    green_tiff_of((GREEN_SIDE, GREEN_SIDE), 72.0, icc)
}

/// [`green_tiff`] of `width` × `height` pixels at `ppi`.
#[allow(clippy::unwrap_used, reason = "a test helper: a TIFF that can't be written fails the test")]
fn green_tiff_of((width, height): (u32, u32), ppi: f64, icc: &[u8]) -> Vec<u8> {
    use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
    let data = GREEN.repeat(width as usize * height as usize);
    let image = Image { width, height, data: &data, photometric: Photometric::Rgb, samples: 3, bits: 8, alpha: false };
    write(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi, icc: Some(icc), xmp: None }).unwrap()
}

/// A JPEG of [`GREEN`] without a profile.
#[allow(clippy::unwrap_used, reason = "a test helper: a JPEG that can't be written fails the test")]
fn untagged_green_jpeg() -> Vec<u8> {
    let mut plain = Vec::new();
    let img = image::RgbImage::from_pixel(GREEN_SIDE, GREEN_SIDE, image::Rgb(GREEN));
    img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut plain, 100)).unwrap();
    plain
}

/// A JPEG of [`GREEN`] with the ICC profile `icc`.
#[allow(clippy::unwrap_used, reason = "a test helper: a profile that can't be written fails the test")]
fn green_jpeg(icc: &[u8]) -> Vec<u8> {
    vectorcraft_doc::cmyk::jpeg_with_icc(&untagged_green_jpeg(), icc).unwrap()
}

/// JPEG `jpeg` with a segment of `data` and the marker `marker` before its other ones.
#[allow(clippy::unwrap_used, reason = "a test helper: data too long for a segment fails the test")]
fn jpeg_with_segment(jpeg: &[u8], marker: u8, data: &[u8]) -> Vec<u8> {
    let len = u16::try_from(data.len() + 2).unwrap().to_be_bytes();
    [&jpeg[..2], &[0xff, marker], &len, data, &jpeg[2..]].concat()
}

/// JPEG `jpeg` with the EXIF data `exif`.
fn jpeg_with_exif(jpeg: &[u8], exif: &[u8]) -> Vec<u8> {
    jpeg_with_segment(jpeg, 0xe1, &[&b"Exif\0\0"[..], exif].concat())
}

/// JPEG `jpeg` with an EXIF block whose Orientation turns it a quarter.
fn turned_jpeg(jpeg: &[u8]) -> Vec<u8> {
    jpeg_with_exif(jpeg, &[b"II\x2a\0\x08\0\0\0\x01\0".as_slice(), &[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0], &[0; 4]].concat())
}

/// Little-endian TIFF `tiff`, which names no orientation, with one that turns it a quarter: its
/// directory written again at the end with the Orientation entry in its place.
#[allow(clippy::unwrap_used, reason = "a test helper: a TIFF without a directory fails the test")]
fn turned_tiff(tiff: &[u8]) -> Vec<u8> {
    let at = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes(tiff[at..at + 2].try_into().unwrap());
    let entries = &tiff[at + 2..at + 2 + usize::from(count) * 12];
    let before = entries.as_chunks::<12>().0.iter().take_while(|e| u16::from_le_bytes([e[0], e[1]]) < 0x112).count() * 12;
    let mut out = tiff.to_vec();
    out.resize(out.len().next_multiple_of(2), 0);
    let directory = u32::try_from(out.len()).unwrap().to_le_bytes();
    out[4..8].copy_from_slice(&directory);
    out.extend((count + 1).to_le_bytes());
    out.extend([&entries[..before], &[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0], &entries[before..], &[0; 4]].concat());
    out
}

/// The file `name` of `bytes` opened with Color Settings' both policies `policy` → the session and
/// the reply's warnings.
#[allow(clippy::unwrap_used, reason = "a test helper: a reply without warnings fails the test")]
fn open_image(name: &str, bytes: &[u8], policy: &str) -> (Session, Vec<String>) {
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": policy, "cmykPolicy": policy}));
    let r = exec(&mut s, "document.open", json!({"name": name, "dataBase64": b64(bytes)}));
    let warnings = r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_owned()).collect();
    (s, warnings)
}

/// Color Settings' RGB policy decides what an RGB image file with another profile than the working
/// space opens as: Preserve Embedded Profiles keeps the file, Off keeps the numbers without the
/// profile, and Convert to Working Space keeps the look with the working space's numbers. A changed
/// image is named in a warning and opens with unsaved changes; the document is tagged with no
/// profile.
#[test]
fn opening_an_rgb_image_file_follows_the_rgb_policy() {
    if !in_own_process("color_settings::opening_an_rgb_image_file_follows_the_rgb_policy") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let (numbers, own) = (GREEN.map(i32::from), green_through(&icc, &cms::working()));
    assert!((numbers[0] - own[0]).abs() > 10, "the profiles differ: {own:?}");
    for (name, file) in [("green.png", green_png(&icc)), ("green.jpg", green_jpeg(&icc)), ("green.tif", green_tiff(&icc))] {
        for (policy, stored, shown, says) in [
            ("preserveEmbedded", numbers, own, None),
            ("off", numbers, numbers, Some("RGB policy is Off")),
            ("convert", own, own, Some("RGB colors were converted from the profile the file embeds")),
        ] {
            let (s, warnings) = open_image(name, &file, policy);
            assert_eq!(warnings.len(), usize::from(says.is_some()), "{name}, {policy}: {warnings:?}");
            for warning in &warnings {
                assert!(says.is_some_and(|says| warning.contains(says)), "{name}, {policy}: {warning}");
            }
            let ds = s.doc().unwrap();
            assert_eq!(ds.is_dirty(), says.is_some(), "{name}, {policy}: unsaved changes");
            assert_eq!(doc_profiles(&ds.doc), (None, None), "{name}, {policy}: the document's profiles");
            assert_eq!(ds.doc.images.len(), 1, "{name}, {policy}: the file's own pixels are left out");
            let (_, pixels, kept) = only_image(&s);
            assert_eq!((pixels.width(), pixels.height()), (GREEN_SIDE, GREEN_SIDE), "{name}, {policy}");
            assert_eq!(kept.is_some(), policy == "preserveEmbedded", "{name}, {policy}: the profile");
            for px in end_pixels(&pixels) {
                assert!(near_rgb(px, stored), "{name}, {policy}: {px:?}, not {stored:?}");
            }
            let got = middle_color(&mut Renderer::new(), &ds.doc);
            assert!(near_rgb(got, shown), "{name}, {policy}: shown as {got:?}, not {shown:?}");
        }
    }
}

/// Off opens a JPEG without its profile and without compressing it again.
#[test]
fn opening_a_jpeg_under_off_keeps_its_compressed_pixels() {
    if !in_own_process("color_settings::opening_a_jpeg_under_off_keeps_its_compressed_pixels") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let jpeg = green_jpeg(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap());
    let (s, _) = open_image("green.jpg", &jpeg, "off");
    let (blob, pixels, icc) = only_image(&s);
    assert_eq!((blob.mime.as_str(), icc), ("image/jpeg", None));
    assert!(blob.bytes.as_slice() == vectorcraft_doc::cmyk::jpeg_without_icc(&jpeg).unwrap(), "the file without its profile");
    let (before, _) = vectorcraft_doc::decode::decode_within(&jpeg, vectorcraft_doc::MAX_RASTER_ALLOC).unwrap().unwrap();
    assert!(pixels == before, "the same pixels");
}

/// Color Settings' CMYK policy decides what a CMYK TIFF with another profile than the working space
/// opens as: Off and Preserve Numbers keep its inks without the profile, and Convert to Working
/// Space gives the inks that print its colors in the working space.
#[test]
fn opening_a_cmyk_tiff_follows_the_cmyk_policy() {
    if !in_own_process("color_settings::opening_a_cmyk_tiff_follows_the_cmyk_policy") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let inks = [0u8, 255, 0, 0];
    let own = std::sync::Arc::new(cms::IccProfile::from_bytes(None, &icc).unwrap());
    let Some(Color::Cmyk { c, m, y, k }) = cms::working().tagged_cmyk(&own, inks.map(|v| f32::from(v) / 255.0)) else {
        panic!("the profile converts")
    };
    let converted = [c, m, y, k].map(|v| (v * 255.0).round() as u8);
    assert!(converted.iter().zip(inks).any(|(a, b)| a.abs_diff(b) > 5), "the profiles differ: {converted:?}");
    let tiff = magenta_cmyk_tiff(Some(&icc));
    for (policy, want, says) in [
        ("preserveEmbedded", inks, None),
        ("off", inks, Some("CMYK policy is Off")),
        ("preserveNumbers", inks, Some("CMYK policy is Preserve Numbers")),
        ("convert", converted, Some("CMYK colors were converted from the profile the file embeds")),
    ] {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": policy}));
        let r = exec(&mut s, "document.open", json!({"name": "magenta.tif", "dataBase64": b64(&tiff)}));
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), usize::from(says.is_some()), "{policy}: {warnings:?}");
        for warning in warnings {
            assert!(says.is_some_and(|says| warning.as_str().unwrap().contains(says)), "{policy}: {warning}");
        }
        let ds = s.doc().unwrap();
        assert_eq!(ds.is_dirty(), says.is_some(), "{policy}: unsaved changes");
        assert_eq!(ds.doc.images.len(), 1, "{policy}: the file's own pixels are left out");
        let blob = ds.doc.images.values().next().unwrap();
        assert_eq!(blob.cmyk_icc_profile().is_some(), policy == "preserveEmbedded", "{policy}: the profile");
        let got = blob.cmyk().unwrap().data;
        assert_eq!(got.len(), 4 * 16 * 16, "{policy}");
        for px in [&got[..4], &got[got.len() - 4..]] {
            for (a, b) in px.iter().zip(want) {
                assert!(a.abs_diff(b) <= 1, "{policy}: {px:?}, not {want:?}");
            }
        }
    }
}

/// Image files without a profile, those of gray samples and those already in the working space open
/// as their files have them under every policy, with nothing to save.
#[test]
fn opening_untagged_gray_and_working_space_images_changes_nothing() {
    if !in_own_process("color_settings::opening_untagged_gray_and_working_space_images_changes_nothing") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let png = |img: image::DynamicImage| {
        let mut png = Vec::new();
        img.write_with_encoder(image::codecs::png::PngEncoder::new(&mut png)).unwrap();
        png
    };
    let gray = image::GrayImage::from_pixel(16, 16, image::Luma([90]));
    // The header of a profile of gray colors.
    let mut gray_icc = vec![0u8; 132];
    gray_icc[..4].copy_from_slice(&132u32.to_be_bytes());
    gray_icc[12..16].copy_from_slice(b"mntr");
    gray_icc[16..20].copy_from_slice(b"GRAY");
    gray_icc[20..24].copy_from_slice(b"XYZ ");
    gray_icc[36..40].copy_from_slice(b"acsp");
    for (name, bytes) in [
        ("plain.png", png(image::RgbImage::from_pixel(16, 16, image::Rgb(GREEN)).into())),
        ("gray.png", png(gray.clone().into())),
        ("tagged-gray.png", tagged_png(&gray.into(), &gray_icc)),
        ("srgb.png", green_png(&cms::icc_bytes(cms::SRGB).unwrap())),
        ("plain.tif", magenta_cmyk_tiff(None)),
    ] {
        for policy in ["preserveEmbedded", "off", "convert"] {
            let (s, warnings) = open_image(name, &bytes, policy);
            assert_eq!(warnings, Vec::<String>::new(), "{name}, {policy}");
            let ds = s.doc().unwrap();
            assert!(!ds.is_dirty(), "{name}, {policy}: nothing to save");
            assert_eq!(ds.doc.images.len(), 1, "{name}, {policy}");
            assert!(ds.doc.images.values().next().unwrap().bytes.as_slice() == bytes.as_slice(), "{name}, {policy}: the file's bytes");
        }
    }
}

/// An image file whose profile is damaged or of other colors than its pixels opens with its color
/// numbers under each policy. Convert to Working Space says so in one warning; there is nothing to
/// save.
#[test]
fn opening_an_image_with_an_unusable_profile_warns_and_keeps_its_colors() {
    if !in_own_process("color_settings::opening_an_image_with_an_unusable_profile_warns_and_keeps_its_colors") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (srgb, cmyk) = (cms::icc_bytes(cms::SRGB).unwrap(), cms::icc_bytes(cms::FOGRA52_CMYK).unwrap());
    for (name, bytes, model) in [
        ("damaged.png", green_png(&[7; 200]), "RGB"),
        ("damaged.jpg", green_jpeg(&[7; 200]), "RGB"),
        ("damaged.tif", green_tiff(&[7; 200]), "RGB"),
        ("turned.jpg", turned_jpeg(&green_jpeg(&[7; 200])), "RGB"),
        ("inks.tif", green_tiff(&cmyk), "RGB"),
        ("other.tif", magenta_cmyk_tiff(Some(&srgb)), "CMYK"),
        ("turned.tif", turned_tiff(&magenta_cmyk_tiff(Some(&srgb))), "CMYK"),
    ] {
        for policy in ["preserveEmbedded", "off", "convert"] {
            let (s, warnings) = open_image(name, &bytes, policy);
            assert!(!s.doc().unwrap().is_dirty(), "{name}, {policy}: nothing to save");
            let images = &s.doc().unwrap().doc.images;
            assert_eq!(images.len(), 1, "{name}, {policy}");
            let blob = images.values().next().unwrap();
            if model == "CMYK" {
                assert!(blob.cmyk().unwrap().data == [0, 255, 0, 0].repeat(16 * 16), "{name}, {policy}: the inks");
            } else {
                for px in end_pixels(&only_image(&s).1) {
                    assert!(near_rgb(px, GREEN.map(i32::from)), "{name}, {policy}: {px:?}");
                }
            }
            assert_eq!(warnings.len(), usize::from(policy == "convert"), "{name}, {policy}: {warnings:?}");
            for warning in &warnings {
                assert!(warning.contains(&format!("isn't a profile of {model} colors")), "{name}: {warnings:?}");
            }
        }
    }
}

/// Placing an RGB TIFF whose profile is damaged, or a turned CMYK one that embeds an RGB profile, says
/// so when the policy for its colors converts, and not when only the other policy does.
#[test]
fn placing_a_tiff_with_an_unusable_profile_warns() {
    if !in_own_process("color_settings::placing_a_tiff_with_an_unusable_profile_warns") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let turned = turned_tiff(&magenta_cmyk_tiff(Some(&cms::icc_bytes(cms::SRGB).unwrap())));
    for (tiff, model) in [(green_tiff(&[7; 200]), "RGB"), (turned, "CMYK")] {
        for (rgb, cmyk) in [("off", "off"), ("convert", "off"), ("off", "convert")] {
            let mut s = session();
            exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": rgb, "cmykPolicy": cmyk}));
            let r = exec(&mut s, "file.place", json!({"name": "damaged.tif", "dataBase64": b64(&tiff)}));
            let warnings = r["warnings"].as_array().unwrap();
            let converts = if model == "CMYK" { cmyk } else { rgb } == "convert";
            assert_eq!(warnings.len(), usize::from(converts), "{model}, {rgb}, {cmyk}: {warnings:?}");
            for warning in warnings {
                assert!(warning.as_str().unwrap().contains(&format!("isn't a profile of {model} colors")), "{warnings:?}");
            }
        }
    }
}

/// An image file that Convert to Working Space converted into a working space other than sRGB
/// carries that profile. The document saved and opened again, and the converted image opened as a
/// file, keep the very same image, and so does a template made from the document.
#[test]
fn a_converted_image_does_not_convert_again() {
    if !in_own_process("color_settings::a_converted_image_does_not_convert_again") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("open-image-again");
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    std::fs::create_dir_all(&dir).unwrap();
    let (wide, p3) = (cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap(), cms::icc_bytes(cms::DISPLAY_P3).unwrap());
    let (image, saved) = (dir.join("green.png"), dir.join("green.vectorcraft"));
    std::fs::write(&image, green_png(&wide)).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::DISPLAY_P3, "rgbPolicy": "convert"}));
    let want = green_through(&wide, &cms::working());
    assert!((want[0] - i32::from(GREEN[0])).abs() > 3, "the profiles differ: {want:?}");

    let (r, mut opened) = open_with(&image, json!({}));
    assert_eq!(r.unwrap()["warnings"].as_array().unwrap().len(), 1);
    let (converted, pixels, icc) = only_image(&opened);
    assert_eq!(icc.as_deref(), Some(&*p3), "in the working space");
    for px in end_pixels(&pixels) {
        for (a, b) in px.iter().zip(want) {
            assert!((a - b).abs() <= 1, "{px:?}, not {want:?}");
        }
    }
    exec(&mut opened, "file.saveAs", json!({"path": saved.to_str().unwrap()}));
    let (again, template) = (dir.join("converted.png"), dir.join("template.png"));
    std::fs::write(&again, converted.bytes.as_slice()).unwrap();
    std::fs::write(&template, green_png(&wide)).unwrap();
    for path in [&saved, &again] {
        let (r, reopened) = open_with(path, json!({}));
        assert_eq!(r.unwrap()["warnings"], json!([]), "{path:?}");
        assert!(!reopened.doc().unwrap().is_dirty(), "{path:?}: nothing to save");
        assert!(only_image(&reopened).0.bytes == converted.bytes, "{path:?}: the same image");
    }
    // New from Template takes an image file in as File › Open does.
    let r = exec(&mut s, "file.newFromTemplate", json!({"path": template.to_str().unwrap()}));
    assert_eq!(r["warnings"].as_array().unwrap().len(), 1, "{r}");
    assert!(only_image(&s).0.bytes == converted.bytes, "converted as File › Open does");
}

/// The file `name` of `bytes` opened by `document.open` with the params `extra` in a new session →
/// the reply, and the session.
#[allow(clippy::unwrap_used, reason = "a test helper: params that are not an object fail the test")]
fn open_bytes_with(name: &str, bytes: &[u8], extra: &serde_json::Value) -> (Result<serde_json::Value, String>, Session) {
    let mut s = session();
    let mut p = json!({"name": name, "dataBase64": b64(bytes)});
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    let r = s.execute("document.open", &p).map_err(|e| e.to_string());
    (r, s)
}

/// A PNG of [`GREEN`] without a profile.
#[allow(clippy::unwrap_used, reason = "a test helper: a PNG that can't be written fails the test")]
fn untagged_green_png() -> Vec<u8> {
    let mut png = Vec::new();
    let img = image::RgbImage::from_pixel(GREEN_SIDE, GREEN_SIDE, image::Rgb(GREEN));
    img.write_with_encoder(image::codecs::png::PngEncoder::new(&mut png)).unwrap();
    png
}

/// The header of a CMYK profile with nothing a transform can be read from.
fn broken_cmyk_icc() -> Vec<u8> {
    let mut broken = vec![0u8; 400];
    broken[..4].copy_from_slice(&400u32.to_be_bytes());
    broken[12..16].copy_from_slice(b"prtr");
    broken[16..20].copy_from_slice(b"CMYK");
    broken[20..24].copy_from_slice(b"Lab ");
    broken[36..40].copy_from_slice(b"acsp");
    broken
}

/// `document.open`'s `profileChoice` answers for an RGB image file whose profile is not the working
/// space, whatever the policy: Use Embedded keeps the file, Convert keeps the look with the working
/// space's numbers, and Discard keeps the numbers without the profile. The document is tagged with
/// no profile. An answer for a missing profile is not used: the policy decides.
#[test]
fn an_rgb_image_file_opens_as_the_question_about_its_profile_is_answered() {
    if !in_own_process("color_settings::an_rgb_image_file_opens_as_the_question_about_its_profile_is_answered") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let (numbers, own) = (GREEN.map(i32::from), green_through(&icc, &cms::working()));
    assert!((numbers[0] - own[0]).abs() > 10, "the profiles differ: {own:?}");
    let files = [("green.png", green_png(&icc)), ("green.jpg", green_jpeg(&icc)), ("green.tif", green_tiff(&icc))];
    for policy in ["preserveEmbedded", "off", "convert"] {
        exec(&mut session(), "edit.colorSettings", json!({"rgbPolicy": policy}));
        for (name, file) in &files {
            for (choice, stored, shown, says) in [
                ("useEmbedded", numbers, own, None),
                ("convert", own, own, Some("RGB colors were converted from the profile the file embeds")),
                ("discard", numbers, numbers, Some("RGB profile the file embeds was discarded, as chosen when it was opened")),
            ] {
                let what = format!("{name}, {policy}, {choice}");
                let (r, s) = open_bytes_with(name, file, &json!({"profileChoice": choice}));
                let r = r.unwrap();
                assert_eq!(r["profileChoice"], json!({"issue": "mismatch", "model": "rgb", "choice": choice}), "{what}");
                let warnings = r["warnings"].as_array().unwrap();
                assert_eq!(warnings.len(), usize::from(says.is_some()), "{what}: {warnings:?}");
                for warning in warnings {
                    assert!(says.is_some_and(|says| warning.as_str().unwrap().contains(says)), "{what}: {warning}");
                }
                let ds = s.doc().unwrap();
                assert_eq!(ds.is_dirty(), says.is_some(), "{what}: unsaved changes");
                assert_eq!(doc_profiles(&ds.doc), (None, None), "{what}: the document's profiles");
                let (_, pixels, kept) = only_image(&s);
                assert_eq!(kept.is_some(), choice == "useEmbedded", "{what}: the profile");
                for px in end_pixels(&pixels) {
                    assert!(near_rgb(px, stored), "{what}: {px:?}, not {stored:?}");
                }
                let got = middle_color(&mut Renderer::new(), &ds.doc);
                assert!(near_rgb(got, shown), "{what}: shown as {got:?}, not {shown:?}");
            }
            let (r, unused) = open_bytes_with(name, file, &json!({"profileChoice": "assign", "assignProfile": cms::DISPLAY_P3}));
            assert!(r.unwrap().get("profileChoice").is_none(), "{name}, {policy}: the image has a profile");
            let (_, by_policy) = open_bytes_with(name, file, &json!({}));
            assert_eq!(doc_profiles(&unused.doc().unwrap().doc), (None, None), "{name}, {policy}");
            assert!(only_image(&unused).0.bytes == only_image(&by_policy).0.bytes, "{name}, {policy}: as the policy says");
        }
    }
}

/// `document.open`'s `profileChoice` answers for a CMYK TIFF whose profile is not the working space,
/// whatever the policy: Use Embedded shows the inks through the profile, Convert gives the inks that
/// print its colors in the working space, and Discard keeps the inks without the profile.
#[test]
fn a_cmyk_image_file_opens_as_the_question_about_its_profile_is_answered() {
    if !in_own_process("color_settings::a_cmyk_image_file_opens_as_the_question_about_its_profile_is_answered") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let inks = [0u8, 255, 0, 0];
    let own = std::sync::Arc::new(cms::IccProfile::from_bytes(None, &icc).unwrap());
    let Some(Color::Cmyk { c, m, y, k }) = cms::working().tagged_cmyk(&own, inks.map(|v| f32::from(v) / 255.0)) else {
        panic!("the profile converts")
    };
    let converted = [c, m, y, k].map(|v| (v * 255.0).round() as u8);
    assert!(converted.iter().zip(inks).any(|(a, b)| a.abs_diff(b) > 5), "the profiles differ: {converted:?}");
    let tiff = magenta_cmyk_tiff(Some(&icc));
    for policy in ["preserveEmbedded", "off", "preserveNumbers", "convert"] {
        exec(&mut session(), "edit.colorSettings", json!({"cmykPolicy": policy}));
        for (choice, want, says) in [
            ("useEmbedded", inks, None),
            ("convert", converted, Some("CMYK colors were converted from the profile the file embeds")),
            ("discard", inks, Some("CMYK profile the file embeds was discarded, as chosen when it was opened")),
        ] {
            let (r, s) = open_bytes_with("magenta.tif", &tiff, &json!({"profileChoice": choice}));
            let r = r.unwrap();
            assert_eq!(r["profileChoice"], json!({"issue": "mismatch", "model": "cmyk", "choice": choice}), "{policy}, {choice}");
            let warnings = r["warnings"].as_array().unwrap();
            assert_eq!(warnings.len(), usize::from(says.is_some()), "{policy}, {choice}: {warnings:?}");
            for warning in warnings {
                assert!(says.is_some_and(|says| warning.as_str().unwrap().contains(says)), "{policy}, {choice}: {warning}");
            }
            let nodes = image_nodes(&s);
            assert_eq!(nodes.len(), 1, "{policy}, {choice}");
            assert_eq!(nodes[0].extras().embedded_profile, choice == "useEmbedded", "{policy}, {choice}: shown through its own profile");
            let images = &s.doc().unwrap().doc.images;
            assert_eq!(images.len(), 1, "{policy}, {choice}");
            let blob = images.values().next().unwrap();
            assert_eq!(blob.cmyk_icc_profile().is_some(), choice == "useEmbedded", "{policy}, {choice}: the profile");
            let got = blob.cmyk().unwrap().data;
            assert_eq!(got.len(), 4 * 16 * 16, "{policy}, {choice}");
            for (a, b) in got.iter().zip(want.iter().cycle()) {
                assert!(a.abs_diff(*b) <= 1, "{policy}, {choice}: {a}, not {b}");
            }
        }
    }
}

/// Use Embedded Profile keeps a CMYK JPEG as the file has it, whatever the policy, and shows its inks
/// through that profile. A file opened in CMYK mode shows them through the working space, which the
/// warning says. Discard takes the profile off.
#[test]
fn a_cmyk_jpeg_keeps_its_profile_when_the_answer_uses_it() {
    if !in_own_process("color_settings::a_cmyk_jpeg_keeps_its_profile_when_the_answer_uses_it") {
        return;
    }
    use vectorcraft_render::encode::jpeg::{self, ColorModel, JpegOptions};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    exec(&mut session(), "edit.colorSettings", json!({"cmykPolicy": "off"}));
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let options = JpegOptions { color_model: ColorModel::Cmyk, embed_icc: false, ..Default::default() };
    let plain = jpeg::encode(&[0, 255, 0, 0].repeat(16 * 16), 16, 16, 100, None, &options).unwrap();
    let file = vectorcraft_doc::cmyk::jpeg_with_icc(&plain, &icc).unwrap();
    for (choice, mode, says) in [
        ("useEmbedded", "rgb", None),
        ("useEmbedded", "cmyk", Some("the CMYK profile the image embeds was kept, and its inks show through the working CMYK profile")),
        ("discard", "rgb", Some("the CMYK profile the file embeds was discarded, as chosen when it was opened")),
    ] {
        let what = format!("{choice}, {mode}");
        let (r, s) = open_bytes_with("magenta.jpg", &file, &json!({"profileChoice": choice, "colorMode": mode}));
        let r = r.unwrap();
        assert_eq!(r["profileChoice"], json!({"issue": "mismatch", "model": "cmyk", "choice": choice}), "{what}");
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), usize::from(says.is_some()), "{what}: {warnings:?}");
        for warning in warnings {
            assert!(says.is_some_and(|says| warning.as_str().unwrap().contains(says)), "{what}: {warning}");
        }
        assert_eq!(shown_through_own(&s), [says.is_none()], "{what}: shown through its own profile");
        let images = &s.doc().unwrap().doc.images;
        assert_eq!(images.len(), 1, "{what}");
        let blob = images.values().next().unwrap();
        assert_eq!(blob.bytes.as_slice() == file.as_slice(), choice == "useEmbedded", "{what}: the file's bytes");
        assert_eq!(blob.cmyk_icc_profile().is_some(), choice == "useEmbedded", "{what}: the profile");
    }
}

/// An RGB image file without a profile, or with one that can't be used, is missing one: Leave opens
/// it as the file has it, and an assigned profile goes to the document and to the image, whose
/// numbers stay. The warning for a profile that can't be used is the one the policy gives.
#[test]
fn an_rgb_image_file_without_a_usable_profile_takes_the_assigned_one() {
    if !in_own_process("color_settings::an_rgb_image_file_without_a_usable_profile_takes_the_assigned_one") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let p3 = cms::icc_bytes(cms::DISPLAY_P3).unwrap();
    let jpeg = vectorcraft_doc::cmyk::jpeg_without_icc(&green_jpeg(&p3)).unwrap();
    for (name, file, damaged) in [
        ("plain.png", untagged_green_png(), false),
        ("plain.jpg", jpeg, false),
        ("damaged.png", green_png(&[7; 200]), true),
        ("damaged.jpg", green_jpeg(&[7; 200]), true),
        ("damaged.tif", green_tiff(&[7; 200]), true),
    ] {
        for policy in ["preserveEmbedded", "off", "convert"] {
            exec(&mut session(), "edit.colorSettings", json!({"rgbPolicy": policy, "cmykPolicy": policy}));
            for (choice, profile) in [
                (json!({"profileChoice": "leave"}), None),
                (json!({"profileChoice": "assignWorking"}), Some(cms::canonical_name(cms::SRGB))),
                (json!({"profileChoice": "assign", "assignProfile": cms::DISPLAY_P3}), Some(cms::DISPLAY_P3)),
            ] {
                let what = format!("{name}, {policy}, {choice}");
                let (r, s) = open_bytes_with(name, &file, &choice);
                let r = r.unwrap();
                assert_eq!(r["profileChoice"], json!({"issue": "missing", "model": "rgb", "choice": choice["profileChoice"]}), "{what}");
                let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap()).collect();
                let count = |says: &str| warnings.iter().filter(|w| w.contains(says)).count();
                let warned = usize::from(damaged && policy == "convert");
                assert_eq!(count("isn't a profile of RGB colors"), warned, "{what}: {warnings:?}");
                assert_eq!(count("the document was assigned the RGB profile"), usize::from(profile.is_some()), "{what}: {warnings:?}");
                assert_eq!(warnings.len(), warned + usize::from(profile.is_some()), "{what}: {warnings:?}");
                let ds = s.doc().unwrap();
                assert_eq!(ds.is_dirty(), profile.is_some(), "{what}: unsaved changes");
                assert_eq!(doc_profiles(&ds.doc).0.as_deref(), profile, "{what}");
                let (blob, pixels, icc) = only_image(&s);
                for px in end_pixels(&pixels) {
                    assert!(near_rgb(px, GREEN.map(i32::from)), "{what}: {px:?}");
                }
                if profile == Some(cms::DISPLAY_P3) {
                    assert!(icc.as_deref() == Some(&*p3), "{what}: the image has the assigned profile");
                } else if !name.ends_with(".tif") {
                    assert!(blob.bytes.as_slice() == file.as_slice(), "{what}: pixels without a profile are sRGB");
                }
            }
        }
    }
}

/// A CMYK image file without a profile, or with one that can't be used, is missing one: an assigned
/// profile goes to the document, through which the inks show, and the inks stay. A profile of other
/// colors is refused, and nothing opens.
#[test]
fn a_cmyk_image_file_without_a_usable_profile_takes_the_assigned_one() {
    if !in_own_process("color_settings::a_cmyk_image_file_without_a_usable_profile_takes_the_assigned_one") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let srgb = cms::icc_bytes(cms::SRGB).unwrap();
    exec(&mut session(), "edit.colorSettings", json!({"cmyk": cms::FOGRA51_CMYK, "cmykPolicy": "preserveEmbedded"}));
    for (name, file) in [
        ("plain.tif", magenta_cmyk_tiff(None)),
        ("other.tif", magenta_cmyk_tiff(Some(&srgb))),
        ("broken.tif", magenta_cmyk_tiff(Some(&broken_cmyk_icc()))),
    ] {
        for (choice, profile) in [
            (json!({"profileChoice": "leave"}), None),
            (json!({"profileChoice": "assignWorking"}), Some(cms::FOGRA51_CMYK)),
            (json!({"profileChoice": "assign", "assignProfile": cms::FOGRA52_CMYK}), Some(cms::FOGRA52_CMYK)),
        ] {
            let what = format!("{name}, {choice}");
            let (r, s) = open_bytes_with(name, &file, &choice);
            let r = r.unwrap();
            assert_eq!(r["profileChoice"], json!({"issue": "missing", "model": "cmyk", "choice": choice["profileChoice"]}), "{what}");
            let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap()).collect();
            let through = if profile.is_some() { "show through the document's CMYK profile" } else { "show through the working CMYK profile" };
            let broken = usize::from(name == "broken.tif");
            assert_eq!(warnings.iter().filter(|w| w.contains(through)).count(), broken, "{what}: {warnings:?}");
            assert_eq!(warnings.len(), broken + usize::from(profile.is_some()), "{what}: {warnings:?}");
            assert_eq!(doc_profiles(&s.doc().unwrap().doc), (None, profile.map(str::to_owned)), "{what}");
            let nodes = image_nodes(&s);
            assert_eq!(nodes.len(), 1, "{what}");
            assert!(!nodes[0].extras().embedded_profile, "{what}: shown through the document's profile");
            let images = &s.doc().unwrap().doc.images;
            assert_eq!(images.len(), 1, "{what}");
            let blob = images.values().next().unwrap();
            assert!(blob.cmyk().unwrap().data == [0, 255, 0, 0].repeat(16 * 16), "{what}: the inks");
        }
        let (r, none) = open_bytes_with(name, &file, &json!({"profileChoice": "assign", "assignProfile": cms::DISPLAY_P3}));
        assert!(r.unwrap_err().contains("unknown cmyk profile"), "{name}: an RGB profile can't tag inks");
        assert_eq!(none.documents().len(), 1, "{name}: nothing opened");
    }
}

/// What File › Open asks about an image file: a mismatch names the profile the image embeds, an
/// image without a usable profile is missing one, and there is no question for the working space of
/// the image's model, for gray samples, for a BMP color table of grays and for inks read into RGB.
/// The prompt starts on what the policy of that model does. Opening without asking never has a
/// question.
#[test]
fn the_question_about_an_image_file_is_about_its_image() {
    if !in_own_process("color_settings::the_question_about_an_image_file_is_about_its_image") {
        return;
    }
    use vectorcraft_doc::ColorMode::{Cmyk, Rgb};
    use vectorcraft_engine::cmd::fileio::read_for_open_asking;
    use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    exec(
        &mut session(),
        "edit.colorSettings",
        json!({"rgb": cms::DISPLAY_P3, "cmyk": cms::FOGRA51_CMYK, "rgbPolicy": "convert", "cmykPolicy": "off",
            "askMismatchOpen": true, "askMissingOpen": true}),
    );
    let (wide, press) = (cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap(), cms::icc_bytes(cms::FOGRA52_CMYK).unwrap());
    let own_press = cms::working().cmyk_icc_bytes().unwrap();
    let mut gray = Vec::new();
    image::GrayImage::from_pixel(4, 4, image::Luma([90])).write_with_encoder(image::codecs::png::PngEncoder::new(&mut gray)).unwrap();
    // A 2 × 2 Targa file of image type `kind`: 3 black-and-white, 2 true-color.
    let targa = |kind: u8, pixels: &[u8]| {
        let mut file = vec![0, 0, kind, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 2, 0, pixels.len() as u8 * 2, 0];
        file.extend_from_slice(pixels);
        file
    };
    // A 2 × 2 BMP file of 8 bits per pixel with the color table `colors` after a 12-byte core header
    // (`core`, always 256 colors) or a 40-byte one.
    let bmp = |core: bool, colors: &[[u8; 3]]| {
        let start = if core { 26 + colors.len() * 3 } else { 54 + colors.len() * 4 };
        let mut file = b"BM".to_vec();
        for field in [start as u32 + 8, 0, start as u32] {
            file.extend(field.to_le_bytes());
        }
        if core {
            file.extend(12u32.to_le_bytes());
            file.extend([2, 0, 2, 0, 1, 0, 8, 0]);
        } else {
            for field in [40, 2, 2, 0x0008_0001, 0, 0, 0, 0, colors.len() as u32, 0] {
                file.extend(field.to_le_bytes());
            }
        }
        for [r, g, b] in colors {
            file.extend([*b, *g, *r]);
            file.extend((!core).then_some(0));
        }
        file.extend([0, 1, 0, 0, 1, 0, 0, 0]);
        file
    };
    let mut table = [[90; 3]; 256];
    let core_gray = bmp(true, &table);
    table[255] = [90, 90, 91];
    let mut rgb_bmp = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(4, 4, image::Rgb([90; 3])).write_to(&mut rgb_bmp, image::ImageFormat::Bmp).unwrap();
    // Inks with an alpha channel are read into RGB.
    let data = [0u8, 255, 0, 0, 128].repeat(16);
    let see_through = Image { width: 4, height: 4, data: &data, photometric: Photometric::Separated, samples: 5, bits: 8, alpha: true };
    let layout = Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None };
    let see_through = write(&see_through, &layout).unwrap();
    // A TIFF file whose first page is a gray reduced copy of `page`, which is shown.
    let after_a_thumbnail = |mut page: Vec<u8>| {
        page.resize(page.len().next_multiple_of(2), 0);
        let thumbnail = page.len() as u32;
        let next = page.splice(4..8, thumbnail.to_le_bytes()).collect::<Vec<_>>();
        let entries = [(254u16, 1u32), (256, 1), (257, 1), (258, 8), (259, 1), (262, 1), (273, 0), (277, 1), (278, 1), (279, 1)];
        page.extend((entries.len() as u16).to_le_bytes());
        for (tag, value) in entries {
            // One LONG value each.
            page.extend([tag.to_le_bytes(), 4u16.to_le_bytes()].concat());
            page.extend([1, value].map(u32::to_le_bytes).concat());
        }
        page.extend(next);
        page
    };
    // A BigTIFF file of one RGB pixel, with the profile `icc` when it is not empty.
    let big_tiff = |icc: &[u8]| {
        let mut file = b"II+\0\x08\0\0\0".to_vec();
        let directory = (20 + icc.len()).next_multiple_of(2);
        file.extend((directory as u64).to_le_bytes());
        file.extend(GREEN);
        file.push(0);
        file.extend(icc);
        file.resize(directory, 0);
        let mut entries: Vec<(u16, u16, u64, u64)> = vec![
            (256, 3, 1, 1),
            (257, 3, 1, 1),
            (258, 3, 3, 0x0008_0008_0008),
            (259, 3, 1, 1),
            (262, 3, 1, 2),
            (273, 4, 1, 16),
            (277, 3, 1, 3),
            (278, 3, 1, 1),
            (279, 4, 1, 3),
        ];
        entries.extend((!icc.is_empty()).then_some((34675, 7, icc.len() as u64, 20)));
        file.extend((entries.len() as u64).to_le_bytes());
        for (tag, kind, count, value) in entries {
            file.extend([tag.to_le_bytes(), kind.to_le_bytes()].concat());
            file.extend([count, value].map(u64::to_le_bytes).concat());
        }
        file.extend([0; 8]);
        file
    };
    let green = GREEN.repeat(16);
    let green = Image { width: 4, height: 4, data: &green, photometric: Photometric::Rgb, samples: 3, bits: 8, alpha: false };
    let untagged_tiff = write(&green, &layout).unwrap();
    let (jpeg_2000, swapped) = tagged_jpeg_2000();
    // A header that reads as one of a known version, still without a transform.
    let mut empty = broken_cmyk_icc();
    empty[8] = 4;
    // A press profile without its tables from Lab to inks, so an image's inks can't show through it.
    let mut one_way = press.to_vec();
    let tags = u32::from_be_bytes(one_way[128..132].try_into().unwrap()) as usize;
    for tag in one_way[132..132 + tags * 12].as_chunks_mut::<12>().0.iter_mut().filter(|tag| tag.starts_with(b"B2A")) {
        tag[0] = b'x';
    }
    assert!(one_way != *press && !cms::IccProfile::from_bytes(None, &one_way).unwrap().usable());
    let [_, (_, one_way_jpeg), _] = magenta_cmyk_files(&one_way);
    let name_of = |icc: &[u8]| Some(cms::IccProfile::from_bytes(None, icc).unwrap().name);
    let (mismatch, missing) = (ProfileIssue::Mismatch, ProfileIssue::Missing);
    let png = untagged_green_png();
    let png_in_p3 = [&png[..33], &png_chunk(b"cICP", &[12, 13, 0, 1]), &png[33..]].concat();
    let without_a_profile = green_files_without_a_profile().into_iter().map(|(name, bytes, named)| {
        let asked = (!named).then_some((missing, Rgb, None, "assignWorking"));
        (name, bytes, asked)
    });
    for (name, bytes, want) in without_a_profile.chain([
        ("wide.png", green_png(&wide), Some((mismatch, Rgb, name_of(&wide), "convert"))),
        ("wide.jpg", green_jpeg(&wide), Some((mismatch, Rgb, name_of(&wide), "convert"))),
        ("wide.tif", green_tiff(&wide), Some((mismatch, Rgb, name_of(&wide), "convert"))),
        ("own.png", green_png(&cms::icc_bytes(cms::DISPLAY_P3).unwrap()), None),
        ("plain.png", untagged_green_png(), Some((missing, Rgb, None, "assignWorking"))),
        ("damaged.png", green_png(&[7; 200]), Some((missing, Rgb, None, "assignWorking"))),
        ("damaged.tif", green_tiff(&[7; 200]), Some((missing, Rgb, None, "assignWorking"))),
        ("gray.png", gray, None),
        ("gray.tga", targa(3, &[90; 4]), None),
        ("rgb.tga", targa(2, &[90; 12]), Some((missing, Rgb, None, "assignWorking"))),
        ("gray.bmp", bmp(false, &[[0; 3], [90; 3]]), None),
        ("color.bmp", bmp(false, &[[90; 3], [90, 90, 200]]), Some((missing, Rgb, None, "assignWorking"))),
        ("core-gray.bmp", core_gray, None),
        ("core-color.bmp", bmp(true, &table), Some((missing, Rgb, None, "assignWorking"))),
        ("rgb.bmp", rgb_bmp.into_inner(), Some((missing, Rgb, None, "assignWorking"))),
        ("srgb.bmp", typed_bmp(124, b"BGRs"), None),
        ("srgb.png", vectorcraft_render::encode::png::with_srgb(untagged_green_png()), None),
        // The image shows the numbers of these two as sRGB, which isn't the space they name.
        ("calibrated.bmp", typed_bmp(124, b"\0\0\0\0"), Some((missing, Rgb, None, "assignWorking"))),
        ("p3.png", png_in_p3, Some((missing, Rgb, None, "assignWorking"))),
        ("embedded.bmp", typed_bmp(124, b"DEBM"), None),
        ("linked.bmp", typed_bmp(124, b"KNIL"), None),
        ("press.tif", magenta_cmyk_tiff(Some(&press)), Some((mismatch, Cmyk, name_of(&press), "discard"))),
        ("own.tif", magenta_cmyk_tiff(Some(&own_press)), None),
        ("plain.tif", magenta_cmyk_tiff(None), Some((missing, Cmyk, None, "leave"))),
        ("broken.tif", magenta_cmyk_tiff(Some(&broken_cmyk_icc())), Some((missing, Cmyk, None, "leave"))),
        ("empty.tif", magenta_cmyk_tiff(Some(&empty)), Some((missing, Cmyk, None, "leave"))),
        ("one-way.tif", magenta_cmyk_tiff(Some(&one_way)), Some((missing, Cmyk, None, "leave"))),
        ("one-way.jpg", one_way_jpeg, Some((missing, Cmyk, None, "leave"))),
        ("see-through.tif", see_through, None),
        ("thumbnail.tif", after_a_thumbnail(untagged_tiff), Some((missing, Rgb, None, "assignWorking"))),
        ("wide-thumbnail.tif", after_a_thumbnail(green_tiff(&wide)), Some((mismatch, Rgb, name_of(&wide), "convert"))),
        ("big.tif", big_tiff(&[]), Some((missing, Rgb, None, "assignWorking"))),
        ("wide-big.tif", big_tiff(&wide), Some((mismatch, Rgb, name_of(&wide), "convert"))),
        ("swapped.jp2", jpeg_2000, Some((mismatch, Rgb, name_of(&swapped), "convert"))),
        ("plain.jp2", include_bytes!("../fixtures/jpeg2000/checker.jp2").to_vec(), None),
    ]) {
        let read = |p: &serde_json::Value, ask: bool| read_for_open_asking(name, &bytes, None, p, false, false, ask).unwrap();
        let asked = read(&json!({}), true).question();
        assert_eq!(asked.map(|q| (q.issue, q.model, q.profile, q.default.id())), want, "{name}");
        let unasked = read(&json!({}), false);
        assert!(unasked.question().is_none() && !unasked.read_left(), "{name}: read without asking");
        assert!(read(&json!({"profileChoice": "leave"}), true).question().is_none(), "{name}: answered by the params");
    }
}

/// The answer about an image file stands when Color Settings change before the file opens: the image
/// is taken in again from the pixels its file has, by the answer and into the new working space.
#[test]
fn an_answer_about_an_image_file_outlasts_a_change_of_the_policy() {
    if !in_own_process("color_settings::an_answer_about_an_image_file_outlasts_a_change_of_the_policy") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (wide, p3) = (cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap(), cms::icc_bytes(cms::DISPLAY_P3).unwrap());
    for (choice, new_policy, says) in [
        (ProfileChoice::Discard, "convert", "was discarded, as chosen when it was opened"),
        (ProfileChoice::Convert, "off", "were converted from the profile the file embeds"),
    ] {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded", "askMismatchOpen": true}));
        let mut waiting = read_for_open_asking("green.png", &green_png(&wide), None, &json!({}), false, false, true).unwrap();
        waiting.answer(choice.clone()).unwrap();
        waiting.finish_read().unwrap();
        exec(&mut s, "edit.colorSettings", json!({"rgb": cms::DISPLAY_P3, "rgbPolicy": new_policy}));
        let r = open_read(&mut s, waiting).unwrap();
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{choice:?}: {warnings:?}");
        assert!(warnings[0].as_str().unwrap().contains(says), "{choice:?}: {warnings:?}");
        let (_, pixels, icc) = only_image(&s);
        assert!(icc.as_deref() == Some(&*p3), "{choice:?}: in the new working space");
        let want = if choice == ProfileChoice::Discard { GREEN.map(i32::from) } else { green_through(&wide, &cms::working()) };
        for px in end_pixels(&pixels) {
            for (a, b) in px.iter().zip(want) {
                assert!((a - b).abs() <= 1, "{choice:?}: {px:?}, not {want:?}");
            }
        }
    }
}

/// The answer about an image file is in the journal with the file's path, so a replay opens the very
/// same image under another policy.
#[test]
fn the_answer_about_an_image_file_replays_from_the_journal() {
    if !in_own_process("color_settings::the_answer_about_an_image_file_replays_from_the_journal") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("open-image-replay");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let path = dir.join("green.png");
    std::fs::write(&path, green_png(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap())).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "preserveEmbedded"}));
    exec(&mut s, "document.open", json!({"path": path.to_str().unwrap(), "profileChoice": "convert"}));
    let converted = only_image(&s);
    assert_eq!(converted.2, None, "converted into sRGB");
    let entries: Vec<_> = s.journal.since(0).iter().filter(|(id, _)| id == "document.open").cloned().collect();
    assert_eq!(entries.len(), 1);
    let (id, params) = &entries[0];
    assert_eq!(params["profileChoice"], "convert");

    let mut again = session();
    exec(&mut again, "edit.colorSettings", json!({"rgbPolicy": "off"}));
    let r = again.replay(id, params).unwrap();
    assert_eq!(r["profileChoice"], json!({"issue": "mismatch", "model": "rgb", "choice": "convert"}));
    assert!(only_image(&again).0.bytes == converted.0.bytes, "the same image");
}

/// An image file that waits for the profile question converts once, into the working space the
/// answer asks for. Work canceled part way leaves it to be done, and it is done when the file opens.
#[test]
fn a_waiting_image_file_converts_once_into_the_working_space() {
    if !in_own_process("color_settings::a_waiting_image_file_converts_once_into_the_working_space") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::DISPLAY_P3, "rgbPolicy": "preserveEmbedded", "askMismatchOpen": true}));
    let (wide, p3) = (cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap(), cms::icc_bytes(cms::DISPLAY_P3).unwrap());
    let mut waiting = read_for_open_asking("green.png", &green_png(&wide), None, &json!({}), false, false, true).unwrap();
    assert_eq!(waiting.ask().unwrap().issue, ProfileIssue::Mismatch);
    waiting.answer(ProfileChoice::Convert).unwrap();

    let token = vectorcraft_engine::cancel::CancelToken::new();
    token.cancel();
    assert!(vectorcraft_engine::cancel::scope(&token, None, || waiting.finish_read()).is_err());
    assert!(waiting.read_left(), "left to be done");

    waiting.finish_read().unwrap();
    assert!(!waiting.read_left());
    let r = open_read(&mut s, waiting).unwrap();
    let warnings = r["warnings"].as_array().unwrap();
    let converted = warnings.iter().filter(|w| w.as_str().unwrap().contains("were converted from the profile the file embeds")).count();
    assert_eq!(converted, 1, "{warnings:?}");
    assert_eq!(doc_profiles(&s.doc().unwrap().doc), (None, None));
    let (_, pixels, icc) = only_image(&s);
    assert_eq!(icc.as_deref(), Some(&*p3), "in the working space");
    let want = green_through(&wide, &cms::working());
    for px in end_pixels(&pixels) {
        for (a, b) in px.iter().zip(want) {
            assert!((a - b).abs() <= 1, "{px:?}, not {want:?}");
        }
    }
}

/// An image file read before Color Settings change opens as the settings in force when it opens say,
/// from the pixels its file has: into the new working space, or as its file has it.
#[test]
fn an_image_file_read_before_the_color_settings_change_follows_the_new_ones() {
    if !in_own_process("color_settings::an_image_file_read_before_the_color_settings_change_follows_the_new_ones") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let wide = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let png = green_png(&wide);
    for (new, converted) in
        [(json!({"rgb": cms::DISPLAY_P3, "rgbPolicy": "convert"}), true), (json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded"}), false)]
    {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB, "rgbPolicy": "convert"}));
        let read = read_for_open_asking("green.png", &png, None, &json!({}), false, false, false).unwrap();
        exec(&mut s, "edit.colorSettings", new.clone());
        let r = open_read(&mut s, read).unwrap();
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), usize::from(converted), "{new}: {warnings:?}");
        for warning in warnings {
            assert!(warning.as_str().unwrap().contains(cms::DISPLAY_P3), "{new}: {warning}");
        }
        assert_eq!(s.doc().unwrap().is_dirty(), converted, "{new}");
        let (blob, pixels, icc) = only_image(&s);
        if converted {
            assert!(icc.as_deref() == Some(&*cms::icc_bytes(cms::DISPLAY_P3).unwrap()), "{new}: in the working space");
            let want = green_through(&wide, &cms::working());
            for px in end_pixels(&pixels) {
                for (a, b) in px.iter().zip(want) {
                    assert!((a - b).abs() <= 1, "{new}: {px:?}, not {want:?}");
                }
            }
        } else {
            assert!(blob.bytes.as_slice() == png.as_slice(), "{new}: the file's bytes");
        }
    }
}

/// An image file read to open, or to make a new document from, has its image left to take in again
/// after each change of Color Settings that takes it in otherwise, and after work canceled part way;
/// not after settings stay or come back. It then opens as it does read with the last settings.
#[test]
fn a_read_image_file_is_left_to_do_again_after_each_color_settings_change() {
    if !in_own_process("color_settings::a_read_image_file_is_left_to_do_again_after_each_color_settings_change") {
        return;
    }
    use vectorcraft_engine::cancel::{CancelToken, scope};
    use vectorcraft_engine::cmd::fileio::{TemplatePrefs, open_read, open_template, read_for_open_asking, read_for_template};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let png = green_png(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap());
    for template in [false, true] {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB, "rgbPolicy": "convert"}));
        let mut read = if template {
            read_for_template("green.png", &png, None, &TemplatePrefs::default()).unwrap()
        } else {
            read_for_open_asking("green.png", &png, None, &json!({}), false, false, false).unwrap()
        };
        assert_eq!(read.is_template(), template);
        assert!(!read.read_left(), "read through");

        exec(&mut s, "edit.colorSettings", json!({"rgb": cms::DISPLAY_P3}));
        assert!(read.read_left(), "template: {template}: the working space changed");
        exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB}));
        assert!(!read.read_left(), "template: {template}: the settings came back");

        exec(&mut s, "edit.colorSettings", json!({"rgb": cms::DISPLAY_P3}));
        let token = CancelToken::new();
        token.cancel();
        assert!(scope(&token, None, || read.finish_read()).is_err());
        assert!(read.read_left(), "template: {template}: canceled, so left to do");
        read.finish_read().unwrap();
        assert!(!read.read_left(), "template: {template}: done");

        exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB}));
        assert!(read.read_left(), "template: {template}: changed a second time");
        read.finish_read().unwrap();
        assert!(!read.read_left());
        let opened = open_read(&mut s, read).unwrap();

        let mut at_once = session();
        let want = if template {
            open_template(&mut at_once, "green.png", &png, None).unwrap()
        } else {
            exec(&mut at_once, "document.open", json!({"name": "green.png", "dataBase64": vectorcraft_format::base64_encode(&png)}))
        };
        assert_eq!(opened["warnings"], want["warnings"], "template: {template}");
        assert_eq!(opened["warnings"].as_array().unwrap().len(), 1, "one note, of the last conversion");
        assert!(only_image(&s).0.bytes == only_image(&at_once).0.bytes, "template: {template}: converted once, from the file's pixels");
        let (made, direct) = (s.doc().unwrap(), at_once.doc().unwrap());
        assert_eq!((made.title(), made.is_dirty()), (direct.title(), direct.is_dirty()), "template: {template}");
        assert_eq!((made.path.as_deref(), made.history.undo.len()), (None, 0), "template: {template}");
    }
}

/// An image file read through without a question is asked about once Color Settings change so that
/// they ask one, also when the policies would leave its image as it is. The answer is applied to the
/// pixels the file has, and nothing is left of what was said and changed before. A template asks
/// nothing.
#[test]
fn an_image_file_is_asked_about_when_color_settings_ask_since_it_was_read() {
    if !in_own_process("color_settings::an_image_file_is_asked_about_when_color_settings_ask_since_it_was_read") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{TemplatePrefs, open_read, read_for_open_asking, read_for_template};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let png = green_png(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap());
    for before in [
        // The file's own working space: nothing to ask, nothing to convert.
        json!({"rgb": cms::WIDE_GAMUT_RGB, "rgbPolicy": "convert", "askMismatchOpen": true}),
        // Converted without asking.
        json!({"rgb": cms::SRGB, "rgbPolicy": "convert", "askMismatchOpen": false}),
    ] {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", before.clone());
        let mut read = read_for_open_asking("green.png", &png, None, &json!({}), false, false, true).unwrap();
        let mut template = read_for_template("green.png", &png, None, &TemplatePrefs::default()).unwrap();
        assert!(read.ask().is_none() && !read.read_left(), "{before}: read through");

        exec(&mut s, "edit.colorSettings", json!({"rgb": cms::DISPLAY_P3, "askMismatchOpen": true}));
        let asked = read.ask().unwrap();
        assert_eq!((asked.issue, asked.working.as_str()), (ProfileIssue::Mismatch, cms::canonical_name(cms::DISPLAY_P3)), "{before}");
        assert!(read.read_left(), "{before}: waits for the answer");
        read.answer(ProfileChoice::UseEmbedded).unwrap();
        read.finish_read().unwrap();
        assert!(read.ask().is_none() && !read.read_left(), "{before}: answered");
        let r = open_read(&mut s, read).unwrap();
        assert_eq!(r["profileChoice"], json!({"issue": "mismatch", "model": "rgb", "choice": "useEmbedded"}), "{before}");
        assert_eq!(r["warnings"].as_array().unwrap().len(), 0, "{before}: {r}");
        assert!(only_image(&s).0.bytes.as_slice() == png.as_slice(), "{before}: the file's bytes");
        assert!(!s.doc().unwrap().is_dirty(), "{before}");

        assert!(template.ask().is_none() && template.read_left(), "{before}: a template follows the policy");
        open_read(&mut s, template).unwrap();
        assert!(only_image(&s).0.bytes.as_slice() != png.as_slice(), "{before}: converted");
    }

    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgb": cms::SRGB, "rgbPolicy": "preserveEmbedded", "askMismatchOpen": false}));
    let mut read = read_for_open_asking("green.png", &png, None, &json!({}), false, false, true).unwrap();
    assert!(read.ask().is_none(), "the Ask box is off");
    exec(&mut s, "edit.colorSettings", json!({"askMismatchOpen": true}));
    assert_eq!(read.ask().unwrap().issue, ProfileIssue::Mismatch);
    read.answer(ProfileChoice::Discard).unwrap();
    open_read(&mut s, read).unwrap();
    assert_eq!(only_image(&s).2, None, "the profile is discarded");
}

/// A CMYK TIFF read while the CMYK policy is Preserve Embedded Profiles, and opened after Color
/// Settings change, shows its inks through its own profile only while that policy stays. Its reply
/// has only what the settings in force say of its profile, also of one that can't convert.
#[test]
fn a_cmyk_tiff_read_before_the_policy_changes_stops_showing_through_its_profile() {
    if !in_own_process("color_settings::a_cmyk_tiff_read_before_the_policy_changes_stops_showing_through_its_profile") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    const SHOWN: &str = "so its inks show through the working CMYK profile";
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let broken = broken_cmyk_icc();
    for (name, tiff, usable) in [("tagged.tif", magenta_cmyk_tiff(Some(&icc)), true), ("unusable.tif", magenta_cmyk_tiff(Some(&broken)), false)] {
        for (new, preserved) in [
            (json!({"cmykPolicy": "off"}), false),
            (json!({"cmykPolicy": "preserveNumbers"}), false),
            (json!({"cmykPolicy": "convert"}), false),
            // The images are taken in again, under the same CMYK policy.
            (json!({"rgbPolicy": "off"}), true),
        ] {
            let mut s = session();
            exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "preserveEmbedded", "cmykPolicy": "preserveEmbedded"}));
            let read = read_for_open_asking(name, &tiff, None, &json!({}), false, false, false).unwrap();
            exec(&mut s, "edit.colorSettings", new.clone());
            let r = open_read(&mut s, read).unwrap();
            let nodes = image_nodes(&s);
            assert_eq!(nodes.len(), 1, "{name}, {new}");
            assert_eq!(nodes[0].extras().embedded_profile, preserved && usable, "{name}, {new}: shown through its own profile");
            let warnings = r["warnings"].as_array().unwrap();
            assert_eq!(warnings.len(), usize::from(!(preserved && usable)), "{name}, {new}: {warnings:?}");
            for warning in warnings {
                assert_eq!(warning.as_str().unwrap().contains(SHOWN), preserved, "{name}, {new}: {warning}");
            }
        }
    }
}

/// A 4 × 4 TIFF and a 2 × 2 PSD file of 50% magenta and 78% black, both with a transparency channel,
/// with their names: their inks become RGB as they are decoded.
fn see_through_cmyk_files() -> [(&'static str, Vec<u8>); 2] {
    let mut psd = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
    psd.extend([0, 5]);
    psd.extend([0u8, 0, 0, 2].repeat(2));
    // Eight bits a channel, CMYK, no color mode data and no resources.
    psd.extend([0, 8, 0, 4]);
    psd.extend([0; 8]);
    // The layer count −1 alone: the fifth channel of the merged image is its transparency.
    psd.extend([0, 0, 0, 6, 0, 0, 0, 2, 0xff, 0xff]);
    // The merged image, raw: each ink as 255 less its amount, then the transparency, opaque.
    psd.extend([0, 0]);
    for channel in [255, 127, 255, 55, 255] {
        psd.extend([channel; 4]);
    }
    [("see-through.tif", see_through_cmyk_tiff(4, 4)), ("see-through.psd", psd)]
}

/// A `width` × `height` TIFF of 50% magenta and 78% black with a transparency channel.
#[allow(clippy::unwrap_used, reason = "a test helper: a TIFF that can't be written fails the test")]
fn see_through_cmyk_tiff(width: u32, height: u32) -> Vec<u8> {
    use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
    let data = [0u8, 128, 0, 200, 128].repeat((width * height) as usize);
    let image = Image { width, height, data: &data, photometric: Photometric::Separated, samples: 5, bits: 8, alpha: true };
    write(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None }).unwrap()
}

/// A CMYK image with transparency, whose inks become RGB as it is decoded, is placed and pasted with the
/// pixels of a place under the document's CMYK space and black-point compensation at that time, also
/// when it was read under others: the working ones changed, or the document was assigned a profile. One
/// undo takes it out again.
#[test]
fn a_placed_or_pasted_image_whose_inks_became_rgb_takes_the_cmyk_space_of_the_document() {
    if !in_own_process("color_settings::a_placed_or_pasted_image_whose_inks_became_rgb_takes_the_cmyk_space_of_the_document") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let start = || {
        cms::set_active(&cms::ColorSettings { cmyk: cms::GENERIC_CMYK.into(), bpc: true, ..Default::default() }).unwrap();
        session()
    };
    for (name, file) in see_through_cmyk_files() {
        let data = json!({"name": name, "dataBase64": b64(&file)});
        for (command, change) in [
            ("edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK})),
            ("edit.colorSettings", json!({"bpc": false})),
            ("edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK})),
        ] {
            let mut s = start();
            exec(&mut s, "file.place", data.clone());
            let old = only_image(&s).0.bytes;
            let mut s = start();
            exec(&mut s, command, change.clone());
            exec(&mut s, "file.place", data.clone());
            let want = only_image(&s).0.bytes;
            assert!(want != old, "{name}, {command} {change}: other colors");
            for paste in [false, true] {
                let case = format!("{name}, {command} {change}, paste: {paste}");
                let mut s = start();
                let read = if paste {
                    exec(&mut s, "clipboard.importImage", json!({"dataBase64": data["dataBase64"]}));
                    None
                } else {
                    Some(s.prepare_place(&data).unwrap().read().unwrap())
                };
                exec(&mut s, command, change.clone());
                let r = match read {
                    Some(read) => s.place_read(read).unwrap(),
                    None => exec(&mut s, "edit.paste", json!({})),
                };
                assert!(only_image(&s).0.bytes == want, "{case}: the pixels of a place under the new settings");
                assert!(!r.to_string().contains(OLD_INK_COLORS), "{case}: {r}");
                exec(&mut s, "edit.undo", json!({}));
                assert_eq!(image_nodes(&s).len(), 0, "{case}: undone in one step");
            }
        }
    }
}

/// A linked image whose inks became RGB is decoded again from the bytes that were read of its file, and
/// its link describes the file as it was then: a file that changed before the image is placed shows as
/// modified, also when it kept its size.
#[test]
fn a_linked_image_decoded_again_keeps_the_link_to_the_file_it_was_read_from() {
    if !in_own_process("color_settings::a_linked_image_decoded_again_keeps_the_link_to_the_file_it_was_read_from") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-place-link");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let path = dir.join("see-through.tif");
    let write = |bytes: &[u8], seconds: u64| {
        std::fs::write(&path, bytes).unwrap();
        let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    };
    let under = |cmyk: &str| {
        cms::set_active(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap();
        session()
    };
    let link = |s: &Session| match &image_nodes(s)[0].kind {
        vectorcraft_doc::NodeKind::Image(im) => im.link.clone().unwrap(),
        _ => panic!("an image"),
    };
    let (first, other) = (see_through_cmyk_tiff(4, 4), see_through_cmyk_tiff(2, 8));
    assert_eq!(first.len(), other.len(), "two files of one size");
    let place = json!({"path": path.to_str().unwrap()});

    write(&first, 1_000_000_000);
    let placed_under = |cmyk: &str| {
        let mut s = under(cmyk);
        exec(&mut s, "file.place", place.clone());
        (only_image(&s).0.bytes, link(&s))
    };
    let (generic, (device, at_once)) = (placed_under(cms::GENERIC_CMYK).0, placed_under(cms::DEVICE_CMYK));
    assert!(generic != device, "the spaces give the inks other colors");
    assert_eq!(at_once.modified, Some(1_000_000_000_000), "the link keeps the file's time");

    let mut s = under(cms::GENERIC_CMYK);
    let read = s.prepare_place(&place).unwrap().read().unwrap();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
    write(&other, 1_000_000_100);
    s.place_read(read).unwrap();
    assert!(only_image(&s).0.bytes == device, "the file that was read, in the new colors");
    assert_eq!(link(&s), at_once, "the link to the file that was read");
    let id = image_nodes(&s)[0].id.0;
    assert_eq!(exec(&mut s, "links.info", json!({"id": id}))["status"], "modified");
}

/// An image that shows its saved preview and whose file's inks become RGB is embedded with the pixels of
/// a read of its file under the CMYK space in force when it is embedded, also when the file was read
/// ahead under another. When the file is gone by then, the image keeps the colors it was read with, and
/// the reply says so once.
#[test]
fn an_embedded_image_whose_inks_became_rgb_takes_the_cmyk_space_in_force() {
    if !in_own_process("color_settings::an_embedded_image_whose_inks_became_rgb_takes_the_cmyk_space_in_force") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("policy-embed-inks");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let (path, document) = (dir.join("see-through.tif"), dir.join("linked.vectorcraft"));
    // Larger than a preview, so that the document saves one.
    let tiff = see_through_cmyk_tiff(300, 20);
    std::fs::write(&path, &tiff).unwrap();
    let mut s = session();
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    exec(&mut s, "file.saveAs", json!({"path": document.to_str().unwrap()}));
    let pixels = |s: &Session| only_image(s).1.to_rgba8().into_raw();
    let placed_under = |cmyk: &str| {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert", "cmyk": cmyk}));
        exec(&mut s, "file.place", json!({"path": path.to_str().unwrap(), "link": false}));
        pixels(&s)
    };
    let (generic, device) = (placed_under(cms::GENERIC_CMYK), placed_under(cms::DEVICE_CMYK));
    assert!(generic != device, "the spaces give the inks other colors");

    for gone in [false, true] {
        std::fs::remove_file(&path).unwrap();
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert", "cmyk": cms::GENERIC_CMYK}));
        exec(&mut s, "document.open", json!({"path": document.to_str().unwrap()}));
        assert!(only_image(&s).0.is_proxy(), "the file is missing");
        let id = image_nodes(&s)[0].id.0;
        std::fs::write(&path, &tiff).unwrap();
        let read = s.prepare_embed(&json!({"ids": [id]})).unwrap().read().unwrap();
        exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
        if gone {
            std::fs::remove_file(&path).unwrap();
        }
        let now = || vectorcraft_engine::cmd::fileio::ImagePolicies::of(&s.doc().unwrap().doc);
        assert!(!read.follows(&now()), "to read again");
        let shown = read.shown_in(s.doc().unwrap());
        let read = read.with_shown(now(), shown).unwrap();
        assert!(read.follows(&now()), "gone: {gone}: not tried again");
        s.hand_in_embed(Some(read));
        let r = exec(&mut s, "links.embed", json!({"ids": [id]}));
        assert_eq!(r["embedded"], json!([id]), "gone: {gone}");
        let want = if gone { &generic } else { &device };
        assert!(pixels(&s) == *want, "gone: {gone}");
        let notes = r["warnings"].as_array().map_or(&[][..], Vec::as_slice);
        let kept = notes.iter().filter(|w| *w == OLD_INK_COLORS).count();
        assert_eq!(kept, usize::from(gone), "gone: {gone}: {r}");
        std::fs::write(&path, &tiff).unwrap();
    }
}

/// A CMYK image with transparency, whose inks become RGB as it is decoded, opens with the pixels of a
/// read under the working CMYK space and black-point compensation in force when it opens, also when
/// it was read under others, and its notes, name and unsaved state are those of that read too. New
/// from Template does the same. A canceled second decode leaves it to be done.
#[test]
fn an_image_whose_inks_became_rgb_opens_in_the_cmyk_space_in_force() {
    if !in_own_process("color_settings::an_image_whose_inks_became_rgb_opens_in_the_cmyk_space_in_force") {
        return;
    }
    use vectorcraft_engine::cancel::{CancelToken, scope};
    use vectorcraft_engine::cmd::fileio::{TemplatePrefs, open_read, open_template, read_for_open_asking, read_for_template};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    for (name, file) in see_through_cmyk_files() {
        for (template, new) in [
            (false, json!({"cmyk": cms::DEVICE_CMYK})),
            (true, json!({"cmyk": cms::DEVICE_CMYK})),
            (false, json!({"bpc": false})),
            (true, json!({"bpc": false})),
        ] {
            let open_now = || {
                let mut s = session();
                let r = if template {
                    open_template(&mut s, name, &file, None).unwrap()
                } else {
                    exec(&mut s, "document.open", json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&file)}))
                };
                (s, r)
            };
            let case = format!("{name}, template: {template}, {new}");
            let mut s = session();
            exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "bpc": true}));
            let old = only_image(&open_now().0).0.bytes;
            let mut read = if template {
                read_for_template(name, &file, None, &TemplatePrefs::default()).unwrap()
            } else {
                read_for_open_asking(name, &file, None, &json!({}), false, false, false).unwrap()
            };
            assert!(!read.read_left(), "{case}: read through");

            exec(&mut s, "edit.colorSettings", new.clone());
            assert!(read.read_left(), "{case}: to decode again");
            let token = CancelToken::new();
            token.cancel();
            assert!(scope(&token, None, || read.finish_read()).is_err(), "{case}");
            assert!(read.read_left(), "{case}: canceled, so left to do");
            read.finish_read().unwrap();
            assert!(!read.read_left(), "{case}: done");
            let r = open_read(&mut s, read).unwrap();

            let (at_once, want) = open_now();
            let pixels = only_image(&s).0.bytes;
            assert!(pixels == only_image(&at_once).0.bytes, "{case}: the pixels of a read under the new settings");
            assert!(pixels != old, "{case}: not those of the first read");
            assert_eq!(r["warnings"], want["warnings"], "{case}");
            let (made, direct) = (s.doc().unwrap(), at_once.doc().unwrap());
            assert_eq!((made.title(), made.is_dirty()), (direct.title(), direct.is_dirty()), "{case}");
        }
    }
}

/// The profiles of the document in front do not color an image that is opened: its inks become RGB
/// through the working CMYK space.
#[test]
fn an_opened_image_does_not_take_the_cmyk_profile_of_the_front_document() {
    if !in_own_process("color_settings::an_opened_image_does_not_take_the_cmyk_profile_of_the_front_document") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    for (name, file) in see_through_cmyk_files() {
        let open = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&file)});
        let mut alone = session();
        exec(&mut alone, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "bpc": true}));
        exec(&mut alone, "document.open", open.clone());
        let mut s = session();
        exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK}));
        exec(&mut s, "document.open", open);
        assert!(only_image(&s).0.bytes == only_image(&alone).0.bytes, "{name}");
    }
}

/// A linked file whose inks became RGB as a document was read shows the pixels of a read under the
/// working CMYK space in force when the document opens. The profiles of the document in front do not
/// color it. A document that links to a file without inks has nothing left to do.
#[test]
fn a_linked_file_whose_inks_became_rgb_opens_in_the_cmyk_space_in_force() {
    if !in_own_process("color_settings::a_linked_file_whose_inks_became_rgb_opens_in_the_cmyk_space_in_force") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("linked-inks");
    // Larger than a preview, so that the document saves one and opening it reads the file.
    let data = [0u8, 255, 0, 0, 128].repeat(300 * 20);
    let image = Image { width: 300, height: 20, data: &data, photometric: Photometric::Separated, samples: 5, bits: 8, alpha: true };
    let inks = write(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None }).unwrap();
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::from_pixel(300, 20, image::Rgb([90, 20, 200])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    for (name, file, converted) in [("inks.tif", inks, true), ("plain.png", png.into_inner(), false)] {
        let (path, document) = (dir.join(name), dir.join(format!("{name}.vectorcraft")));
        std::fs::write(&path, &file).unwrap();
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "bpc": true}));
        exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
        exec(&mut s, "file.saveAs", json!({"path": document.to_str().unwrap()}));
        let open = json!({"path": document.to_str().unwrap()});
        let opened = |s: &mut Session| {
            exec(s, "document.open", open.clone());
            only_image(s).0
        };
        let old = opened(&mut session());
        assert!(!old.is_proxy(), "{name}: the file is read");
        // With a document in front that is assigned another CMYK profile.
        let mut assigned = session();
        exec(&mut assigned, "edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK}));
        assert!(opened(&mut assigned).bytes == old.bytes, "{name}: not colored by the document in front");

        let mut s = session();
        let bytes = std::fs::read(&document).unwrap();
        let at = document.to_str().map(str::to_string);
        let mut read = read_for_open_asking("linked.vectorcraft", &bytes, at, &json!({}), false, false, false).unwrap();
        assert!(!read.read_left(), "{name}: read through");
        exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
        assert_eq!(read.read_left(), converted, "{name}");
        read.finish_read().unwrap();
        assert!(!read.read_left(), "{name}: done");
        let r = open_read(&mut s, read).unwrap();
        assert_eq!((&r["missingLinks"], &r["modifiedLinks"]), (&json!([]), &json!([])), "{name}");
        let shown = only_image(&s).0;
        assert!(shown.bytes == opened(&mut session()).bytes, "{name}: the pixels of a read under the new settings");
        assert_eq!(shown.bytes != old.bytes, converted, "{name}");
    }
}

/// A placed document that is gone when the linked files are read again for another CMYK space isn't
/// missing: the document stays as it was first read, with a note.
#[test]
fn a_link_reread_keeps_a_placed_document_whose_file_is_gone() {
    if !in_own_process("color_settings::a_link_reread_keeps_a_placed_document_whose_file_is_gone") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("linked-inks-placed-document");
    let (part, whole) = (dir.join("part.vectorcraft"), dir.join("whole.vectorcraft"));
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "bpc": true}));
    rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    exec(&mut s, "file.saveAs", json!({"path": part}));

    let mut s = session();
    exec(&mut s, "file.place", json!({"path": part, "link": true}));
    exec(&mut s, "file.place", json!({"path": see_through_magenta(&dir), "link": true}));
    exec(&mut s, "file.saveAs", json!({"path": whole}));
    let bytes = std::fs::read(&whole).unwrap();
    let mut s = session();
    let mut read = read_for_open_asking("whole.vectorcraft", &bytes, whole.to_str().map(str::to_owned), &json!({}), false, false, false).unwrap();
    assert!(!read.read_left());

    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
    assert!(read.read_left());
    std::fs::remove_file(&part).unwrap();
    read.finish_read().unwrap();
    let r = open_read(&mut s, read).unwrap();
    assert_eq!(r["missingLinks"], json!([]), "{r}");
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| w == OLD_INK_COLORS), "{r}");
}

/// A link reread keeps an image or placed document over a substitute and accepts identical bytes at a new path.
#[test]
fn a_link_reread_keeps_first_content_over_same_name_substitutes() {
    if !in_own_process("color_settings::a_link_reread_keeps_first_content_over_same_name_substitutes") {
        return;
    }
    use vectorcraft_doc::NodeKind;
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    for (placed, same, moved) in [(false, false, true), (true, false, true), (false, true, true), (false, false, false)] {
        let dir = fresh_dir("link-reread-substitutes");
        let assets = dir.join("assets");
        std::fs::create_dir(&assets).unwrap();
        let (part, whole) = (assets.join("part.vectorcraft"), dir.join("whole.vectorcraft"));
        let image = assets.join("ink.tif");
        let save_part = |path: &std::path::Path, width| {
            let mut s = Session::new();
            exec(&mut s, "file.new", json!({"width": width, "height": 100}));
            rect(&mut s, 10.0, 10.0, 50.0, 50.0);
            exec(&mut s, "file.saveAs", json!({"path": path}));
        };
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "bpc": true}));
        std::fs::write(&image, see_through_cmyk_tiff(300, 20)).unwrap();
        exec(&mut s, "file.place", json!({"path": image, "link": true}));
        if placed {
            save_part(&part, 100);
            exec(&mut s, "file.place", json!({"path": part, "link": true}));
        }
        exec(&mut s, "file.saveAs", json!({"path": whole}));
        let bytes = std::fs::read(&whole).unwrap();
        let mut read = read_for_open_asking("whole.vectorcraft", &bytes, whole.to_str().map(str::to_owned), &json!({}), true, false, false).unwrap();
        assert!(!read.read_left());

        let target = if placed { &part } else { &image };
        let fallback = dir.join(target.file_name().unwrap());
        if same {
            std::fs::rename(target, &fallback).unwrap();
        } else if moved {
            std::fs::remove_file(target).unwrap();
            if placed {
                save_part(&fallback, 200);
            } else {
                std::fs::write(&fallback, see_through_cmyk_tiff(400, 20)).unwrap();
            }
        } else {
            std::fs::write(target, see_through_cmyk_tiff(400, 20)).unwrap();
        }
        exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
        assert!(read.read_left());
        read.finish_read().unwrap();
        let r = open_read(&mut s, read).unwrap();
        assert_eq!(r["missingLinks"], json!([]), "{r}");
        assert_eq!(r["updatedLinks"].as_array().unwrap().len(), usize::from(!moved), "{r}");
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().filter(|w| *w == OLD_INK_COLORS).count(), usize::from(moved && !same), "{r}");
        if placed {
            let mut shown = Vec::new();
            s.doc().unwrap().doc.walk(|n| {
                if let NodeKind::PlacedDocument(placed) = &n.kind {
                    shown.push(placed.link.path.clone());
                }
            });
            assert_eq!(shown, [part.to_str().unwrap()], "{r}");
        } else {
            assert_eq!(only_image(&s).1.width(), if moved { 300 } else { 400 }, "{r}");
            let nodes = image_nodes(&s);
            let NodeKind::Image(image) = &nodes[0].kind else { panic!("an image") };
            let shown = if same { &fallback } else { target };
            assert_eq!(std::path::Path::new(&image.link.as_ref().unwrap().path), shown.as_path(), "{r}");
        }
    }
}

/// An SVG file decoded again keeps the image it was first read with when that file is gone and another one of
/// its name is beside the SVG file. An image that changed is read as it is now.
#[test]
fn an_svg_decoded_again_keeps_a_missing_image_over_a_same_name_fallback() {
    if !in_own_process("color_settings::an_svg_decoded_again_keeps_a_missing_image_over_a_same_name_fallback") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("svg-ink-link-fallback");
    let original = dir.join("images").join("image.tif");
    std::fs::create_dir(original.parent().unwrap()).unwrap();
    std::fs::write(dir.join("image.tif"), see_through_cmyk_tiff(40, 20)).unwrap();
    let document = dir.join("drawing.svg");
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <image href="images/image.tif" width="100" height="100"/>
    </svg>"#;
    let read_svg = || read_for_open_asking("drawing.svg", svg, document.to_str().map(str::to_owned), &json!({}), false, false, false).unwrap();
    for gone in [false, true] {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "bpc": true}));
        std::fs::write(&original, see_through_cmyk_tiff(60, 20)).unwrap();
        let mut read = read_svg();
        assert!(!read.read_left());

        exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
        assert!(read.read_left());
        if gone {
            std::fs::remove_file(&original).unwrap();
            let mut direct = session();
            open_read(&mut direct, read_svg()).unwrap();
            assert_eq!(only_image(&direct).1.width(), 40);
        } else {
            std::fs::write(&original, see_through_cmyk_tiff(80, 20)).unwrap();
        }
        read.finish_read().unwrap();
        let r = open_read(&mut s, read).unwrap();
        assert_eq!(only_image(&s).1.width(), if gone { 60 } else { 80 }, "{r}");
        let nodes = image_nodes(&s);
        let vectorcraft_doc::NodeKind::Image(im) = &nodes[0].kind else { panic!("expected an image") };
        assert_eq!(std::path::Path::new(&im.link.as_ref().unwrap().path), original.as_path());
    }
}

/// Writes a CMYK TIFF of 100% magenta, half transparent and without a profile, in `dir` → its path. Its
/// inks become RGB as it is read. It is larger than a preview, so that a document linking to it keeps
/// one and reads the file when it opens.
#[allow(clippy::unwrap_used, reason = "a test helper: a TIFF that can't be written fails the test")]
fn see_through_magenta(dir: &std::path::Path) -> String {
    use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
    let data = [0u8, 255, 0, 0, 128].repeat(300 * 20);
    let image = Image { width: 300, height: 20, data: &data, photometric: Photometric::Separated, samples: 5, bits: 8, alpha: true };
    let tiff = write(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None }).unwrap();
    let path = dir.join("magenta.tif");
    std::fs::write(&path, tiff).unwrap();
    path.to_str().unwrap().to_string()
}

/// A session with a new document assigned the CMYK profile `cmyk` (`None`: none) in front.
fn session_through(cmyk: Option<&str>) -> Session {
    let mut s = session();
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cmyk}));
    s
}

/// The color of the first pixel of the only image that the document in front stores, read from its file.
#[allow(clippy::unwrap_used, reason = "a test helper: a document without one readable image fails the test")]
fn stored_color(s: &Session) -> [u8; 3] {
    let images: Vec<_> = s.doc().unwrap().doc.images.values().collect();
    assert_eq!(images.len(), 1, "one stored image");
    assert!(!images[0].is_proxy(), "its file is read");
    let (pixels, _) = vectorcraft_doc::decode::decode_within(&images[0].bytes, vectorcraft_doc::MAX_RASTER_ALLOC).unwrap().unwrap();
    pixels.to_rgb8().get_pixel(0, 0).0
}

/// [`see_through_magenta`] in the uncalibrated CMYK space, where each ink takes all of the light of its
/// complement.
const UNCALIBRATED_MAGENTA: [u8; 3] = [255, 0, 255];

/// The CMYK profiles assigned to a document that links to a file and to the document in front.
const OWN_AND_FRONT: [(Option<&str>, Option<&str>); 2] = [(None, Some(cms::DEVICE_CMYK)), (Some(cms::DEVICE_CMYK), None)];

/// Sets the working CMYK space → the color of the file `path` ([`see_through_magenta`]) in a document
/// without a profile, which is not [`UNCALIBRATED_MAGENTA`].
fn working_magenta(path: &str) -> [u8; 3] {
    exec(&mut session(), "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "bpc": true}));
    let mut s = session();
    exec(&mut s, "file.place", json!({"path": path}));
    let color = stored_color(&s);
    assert_ne!(color, UNCALIBRATED_MAGENTA);
    color
}

/// A recovered document reads its linked files with its own color settings, whatever document is in front.
#[test]
fn a_recovered_document_reads_linked_inks_through_its_own_profile() {
    if !in_own_process("color_settings::a_recovered_document_reads_linked_inks_through_its_own_profile") {
        return;
    }
    use vectorcraft_engine::cmd::recovery::MemoryStore;
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("recovered-links");
    let path = see_through_magenta(&dir);
    let working = working_magenta(&path);
    for (own, front) in OWN_AND_FRONT {
        let store = std::sync::Arc::new(MemoryStore::default());
        let mut s = session_through(own);
        s.recovery.set_store(store.clone());
        exec(&mut s, "file.place", json!({"path": path}));
        exec(&mut s, "file.recovery.save", json!({}));
        // The app is gone, and the next one has a document in front when it restores the copy.
        drop(s);
        let mut s = session_through(front);
        s.recovery.set_store(store);
        let r = exec(&mut s, "file.recovery.restore", json!({}));
        assert_eq!(r["restored"].as_array().unwrap().len(), 1, "{r}");
        assert_eq!(doc_profiles(&s.doc().unwrap().doc).1.as_deref(), own);
        assert_eq!(stored_color(&s), own.map_or(working, |_| UNCALIBRATED_MAGENTA), "own: {own:?}, in front: {front:?}");
        // The settings of the restored document, now in front, are in force.
        assert_eq!(cms::active_settings().cmyk, own.unwrap_or(cms::GENERIC_CMYK));
    }
}

/// A new document's symbols from its New Document profile show their linked files through the profile's
/// own color settings, which the new document has too, whatever document was in front.
#[test]
fn a_new_document_reads_the_linked_inks_of_its_profile_through_its_own_settings() {
    if !in_own_process("color_settings::a_new_document_reads_the_linked_inks_of_its_profile_through_its_own_settings") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("profile-links");
    let path = see_through_magenta(&dir);
    let working = working_magenta(&path);
    for (i, (own, front)) in OWN_AND_FRONT.into_iter().enumerate() {
        let mut s = session();
        s.attach_new_doc_profiles(dir.join(format!("profiles-{i}")));
        exec(&mut s, "file.newProfiles.edit", json!({"name": "Print"}));
        exec(&mut s, "edit.assignProfile", json!({"cmyk": own}));
        exec(&mut s, "file.place", json!({"path": path}));
        exec(&mut s, "symbol.new", json!({"name": "Mark"}));
        exec(&mut s, "document.save", json!({}));
        exec(&mut s, "file.new", json!({"preset": "A4", "profile": null}));
        exec(&mut s, "edit.assignProfile", json!({"cmyk": front}));
        assert_eq!(exec(&mut s, "file.new", json!({"preset": "A4"}))["profile"], "Print");
        assert_eq!(doc_profiles(&s.doc().unwrap().doc).1.as_deref(), own);
        assert_eq!(stored_color(&s), own.map_or(working, |_| UNCALIBRATED_MAGENTA), "own: {own:?}, in front: {front:?}");
    }
}

/// Use Profile Defaults brings the pattern of a New Document profile's Default Graphic Style into the
/// document in front, whose color settings its linked file is read with.
#[test]
fn profile_defaults_read_linked_inks_through_the_document_that_takes_them() {
    if !in_own_process("color_settings::profile_defaults_read_linked_inks_through_the_document_that_takes_them") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("profile-default-links");
    let path = see_through_magenta(&dir);
    let working = working_magenta(&path);
    for (i, (own, front)) in OWN_AND_FRONT.into_iter().enumerate() {
        let mut s = session();
        s.attach_new_doc_profiles(dir.join(format!("profiles-{i}")));
        exec(&mut s, "file.newProfiles.edit", json!({"name": "Print"}));
        exec(&mut s, "edit.assignProfile", json!({"cmyk": own}));
        exec(&mut s, "file.place", json!({"path": path}));
        exec(&mut s, "object.pattern.make", json!({"name": "Inks", "edit": false}));
        let painted = rect(&mut s, 10.0, 10.0, 40.0, 40.0);
        exec(&mut s, "paint.setFill", json!({"ids": [painted.0], "swatch": "Inks"}));
        exec(&mut s, "graphicStyle.redefine", json!({"name": "Default Graphic Style"}));
        exec(&mut s, "document.save", json!({}));
        exec(&mut s, "file.new", json!({"preset": "A4", "profile": null}));
        exec(&mut s, "edit.assignProfile", json!({"cmyk": front}));
        assert_eq!(exec(&mut s, "file.newProfiles.applyDefaults", json!({"name": "Print"}))["changed"], true);
        assert_eq!(stored_color(&s), front.map_or(working, |_| UNCALIBRATED_MAGENTA), "own: {own:?}, in front: {front:?}");
    }
}

/// The art of a document placed as an editable copy joins the document in front, and the files it links
/// to are read with that document's color settings.
#[test]
fn a_placed_document_reads_linked_inks_through_the_document_it_is_placed_in() {
    if !in_own_process("color_settings::a_placed_document_reads_linked_inks_through_the_document_it_is_placed_in") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("placed-links");
    let path = see_through_magenta(&dir);
    let working = working_magenta(&path);
    for (i, (own, front)) in OWN_AND_FRONT.into_iter().enumerate() {
        let document = dir.join(format!("linking-{i}.vectorcraft"));
        let mut s = session_through(own);
        exec(&mut s, "file.place", json!({"path": path}));
        exec(&mut s, "file.saveAs", json!({"path": document.to_str().unwrap()}));
        let mut s = session_through(front);
        exec(&mut s, "file.place", json!({"path": document.to_str().unwrap(), "link": false}));
        assert_eq!(stored_color(&s), front.map_or(working, |_| UNCALIBRATED_MAGENTA), "own: {own:?}, in front: {front:?}");
    }
}

/// The colors of the swatch, of the symbol's art and of the fill of the graphic style that are named Mark in
/// the document in front.
#[allow(clippy::unwrap_used, reason = "a test helper: a missing swatch, symbol or style fails the test")]
fn mark_colors(s: &Session) -> [Color; 3] {
    let d = &s.doc().unwrap().doc;
    let filled = |a: &vectorcraft_doc::Appearance| a.fill().and_then(|f| f.paint.color());
    let swatch = d.swatches_iter().find(|w| w.name == "Mark").and_then(|w| w.paint.color());
    let mut art = None;
    d.symbols.iter().find(|y| y.name == "Mark").unwrap().art.walk(&mut |n| art = art.or_else(|| filled(&n.appearance)));
    let style = d.graphic_styles.iter().find(|g| g.name == "Mark").and_then(|g| filled(&g.appearance));
    [swatch, art, style].map(Option::unwrap)
}

/// A new document in another color mode than its New Document profile's has the profile's colors
/// converted through its own color settings, whatever document was in front.
#[test]
fn a_new_document_in_another_color_mode_converts_its_profile_through_its_own_settings() {
    if !in_own_process("color_settings::a_new_document_in_another_color_mode_converts_its_profile_through_its_own_settings") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    exec(&mut session(), "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "bpc": true}));
    let dir = fresh_dir("profile-color-mode");
    let modes = [("cmyk", "rgb", cms::Model::Rgb, json!({"c": 10, "m": 70, "y": 60, "k": 10})), ("rgb", "cmyk", cms::Model::Cmyk, json!("#cc3319"))];
    for (i, (own, front)) in OWN_AND_FRONT.into_iter().enumerate() {
        for (from, to, model, color) in &modes {
            let mut s = session();
            s.attach_new_doc_profiles(dir.join(format!("profiles-{i}-{from}")));
            exec(&mut s, "file.newProfiles.edit", json!({"name": "Print"}));
            exec(&mut s, "edit.assignProfile", json!({"cmyk": own}));
            exec(&mut s, "file.documentColorMode", json!({"mode": from}));
            exec(&mut s, "swatch.new", json!({"name": "Mark", "color": color}));
            let mark = rect(&mut s, 10.0, 10.0, 40.0, 40.0);
            exec(&mut s, "paint.setFill", json!({"ids": [mark.0], "color": color}));
            select(&mut s, &[mark]);
            exec(&mut s, "graphicStyle.new", json!({"name": "Mark"}));
            exec(&mut s, "symbol.new", json!({"name": "Mark"}));
            let before = mark_colors(&s);
            exec(&mut s, "document.save", json!({}));
            exec(&mut s, "file.new", json!({"preset": "A4", "profile": null}));
            exec(&mut s, "edit.assignProfile", json!({"cmyk": front}));
            assert_eq!(exec(&mut s, "file.new", json!({"preset": "A4", "colorMode": to}))["profile"], "Print");
            assert_eq!(doc_profiles(&s.doc().unwrap().doc).1.as_deref(), own);
            let through = |cmyk: Option<&str>| {
                let c = cms::for_document(None, cmyk);
                before.map(|color| c.convert(&color, *model, c.settings().intent))
            };
            let after = mark_colors(&s);
            assert_eq!(after, through(own), "{from} to {to}, own: {own:?}, in front: {front:?}");
            // The settings of the document that was in front give each color other numbers.
            for (color, other) in after.into_iter().zip(through(front)) {
                assert_ne!(color, other, "{from} to {to}");
            }
        }
    }
}

/// Saves a document that links to the image file `path` in `dir`, in its middle → the document's path.
#[allow(clippy::unwrap_used, reason = "a test helper: a path that is not text fails the test")]
fn linking_card(dir: &std::path::Path, path: &str) -> String {
    let card = dir.join("card.vectorcraft").to_str().unwrap().to_string();
    let mut s = session();
    exec(&mut s, "file.place", json!({"path": path, "at": [200, 150]}));
    exec(&mut s, "file.saveAs", json!({"path": card}));
    card
}

/// Places the document `card` linked, in the middle of the document in front → its id.
#[allow(clippy::unwrap_used, reason = "a test helper: a reply without the placed object fails the test")]
fn place_card(s: &mut Session, card: &str) -> u64 {
    let r = exec(s, "file.place", json!({"path": card, "at": [200, 150]}));
    assert_eq!(r["linked"], true, "{r}");
    r["ids"][0].as_u64().unwrap()
}

/// The color `r` draws in the middle of the document in front in `s`, on white, in the document's own
/// color settings.
#[allow(clippy::unwrap_used, reason = "a test helper: a session without a document fails the test")]
fn shown_in_the_middle(r: &mut Renderer, s: &Session) -> [i32; 3] {
    let d = &s.doc().unwrap().doc;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let shown = vectorcraft_engine::cmd::colormgmt::doc_cms(d);
    let px = cms::with_active(shown, || r.render(d, 400, 300, Affine::IDENTITY, &opts).pixels);
    let at = (150 * 400 + 200) * 4;
    [px[at], px[at + 1], px[at + 2]].map(i32::from)
}

/// `color`, half transparent ([`see_through_magenta`]), on white.
fn on_white(color: [u8; 3]) -> [i32; 3] {
    color.map(|v| (i32::from(v) * 128 + 255 * 127) / 255)
}

/// A placed document shows the inks of the file it links to in the colors of the color settings, also
/// after they change and after the document is assigned a profile: on its own, with an effect that draws
/// its art moved, and in a blend.
#[test]
fn a_placed_document_shows_linked_inks_in_the_color_settings_after_they_change() {
    if !in_own_process("color_settings::a_placed_document_shows_linked_inks_in_the_color_settings_after_they_change") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("placed-follows");
    let path = see_through_magenta(&dir);
    let working = on_white(working_magenta(&path));
    let uncalibrated = on_white(UNCALIBRATED_MAGENTA);
    assert!(!near_rgb(working, uncalibrated), "the color settings show other colors");
    let card = linking_card(&dir, &path);
    let changes = [
        ("edit.colorSettings", cms::DEVICE_CMYK, uncalibrated),
        ("edit.colorSettings", cms::GENERIC_CMYK, working),
        ("edit.assignProfile", cms::DEVICE_CMYK, uncalibrated),
    ];
    for drawn in ["on its own", "with an effect", "in a blend"] {
        exec(&mut session(), "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK}));
        let mut s = session();
        let id = place_card(&mut s, &card);
        match drawn {
            "with an effect" => {
                exec(&mut s, "effect.apply", json!({"ids": [id], "effect": "distort.transform", "params": {"moveH": 5}}));
            }
            "in a blend" => {
                let other = place_card(&mut s, &card);
                exec(&mut s, "object.move", json!({"ids": [other], "dx": 0, "dy": 100}));
                exec(&mut s, "object.blend.make", json!({"ids": [id, other], "steps": 1}));
            }
            _ => {}
        }
        let mut r = Renderer::new();
        let shown = shown_in_the_middle(&mut r, &s);
        assert!(near_rgb(shown, working), "{drawn}, as placed: {shown:?}, not {working:?}");
        for (command, cmyk, want) in changes {
            exec(&mut s, command, json!({"cmyk": cmyk}));
            for (renderer, shown) in [("the same", shown_in_the_middle(&mut r, &s)), ("a new", shown_in_the_middle(&mut Renderer::new(), &s))] {
                assert!(near_rgb(shown, want), "{drawn}, {renderer} renderer after {command} {cmyk}: {shown:?}, not {want:?}");
            }
        }
    }
}

/// A profile whose Default Graphic Style is the shipped one, converted when the profile changed color
/// mode, gives the shipped fill and stroke of the color mode asked for, whatever document is in front.
#[test]
fn a_profiles_converted_shipped_style_is_known_whatever_document_is_in_front() {
    if !in_own_process("color_settings::a_profiles_converted_shipped_style_is_known_whatever_document_is_in_front") {
        return;
    }
    use vectorcraft_doc::{Appearance, ColorMode};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    exec(&mut session(), "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "bpc": true}));
    let dir = fresh_dir("profile-shipped-style");
    let default_look = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        d.graphic_style(vectorcraft_doc::DEFAULT_GRAPHIC_STYLE).unwrap().appearance.clone()
    };
    let black_inks = |cmyk: Option<&str>| {
        let c = cms::for_document(None, cmyk);
        c.convert(&Color::BLACK, cms::Model::Cmyk, c.settings().intent)
    };
    let (device, coated) = (Some(cms::DEVICE_CMYK), Some(cms::FOGRA51_CMYK));
    let [working_black, coated_black] = [None, coated].map(black_inks);
    assert_ne!(working_black, coated_black);
    // The CMYK profile of the New Document profile, when it is assigned, and that of the document in front.
    let cases = [(None, false, device), (device, false, None), (device, false, device), (coated, true, None), (coated, true, device)];
    for (i, (own, assigned_first, front)) in cases.into_iter().enumerate() {
        let mut s = session();
        s.attach_new_doc_profiles(dir.join(format!("profiles-{i}")));
        exec(&mut s, "file.newProfiles.edit", json!({"name": "Web"}));
        if assigned_first {
            exec(&mut s, "edit.assignProfile", json!({"cmyk": own}));
        }
        exec(&mut s, "file.documentColorMode", json!({"mode": "cmyk"}));
        // The black stroke has the inks of the settings in use now, not black alone. A profile assigned
        // afterward leaves them.
        let look = default_look(&s);
        assert_ne!(look, Appearance::default_art_for_mode(ColorMode::Cmyk));
        let stroke = look.stroke().and_then(|l| l.paint.color());
        assert_eq!(stroke, Some(if assigned_first { coated_black } else { working_black }));
        exec(&mut s, "edit.assignProfile", json!({"cmyk": own}));
        // The document itself knows the shipped style too: its default stroke is black alone.
        exec(&mut s, "paint.default", json!({}));
        assert_eq!(s.paint.stroke.color(), Some(Color::cmyk(0.0, 0.0, 0.0, 1.0)), "own: {own:?}");
        exec(&mut s, "document.save", json!({}));
        exec(&mut s, "file.new", json!({"preset": "A4", "profile": null}));
        exec(&mut s, "edit.assignProfile", json!({"cmyk": front}));
        exec(&mut s, "file.newProfiles.applyDefaults", json!({"name": "Web"}));
        assert_eq!(default_look(&s), Appearance::default_art_for_mode(ColorMode::Cmyk), "own: {own:?}, in front: {front:?}");
        assert_eq!(exec(&mut s, "file.new", json!({"preset": "A4", "profile": "Web", "colorMode": "rgb"}))["profile"], "Web");
        assert_eq!(default_look(&s), Appearance::default_art_for_mode(ColorMode::Rgb), "own: {own:?}, in front: {front:?}");
    }
}

/// `document.open` with `linkPages` and `colorMode` converts the new document's swatches through its own
/// color settings, whatever document is in front.
#[test]
fn a_document_of_linked_pages_takes_a_color_mode_through_its_own_settings() {
    if !in_own_process("color_settings::a_document_of_linked_pages_takes_a_color_mode_through_its_own_settings") {
        return;
    }
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    exec(&mut session(), "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "bpc": true}));
    let dir = fresh_dir("linked-pages-color-mode");
    let path = dir.join("page.pdf");
    std::fs::write(&path, pdf(&[PdfPage::new(100.0, 50.0, "1 0 0 rg 0 0 100 50 re f")], None)).unwrap();
    let red = |s: &Session| s.doc().unwrap().doc.swatches_iter().find(|w| w.name == "Red").and_then(|w| w.paint.color()).unwrap();
    let mut s = session_through(Some(cms::DEVICE_CMYK));
    exec(&mut s, "document.open", json!({"path": path.to_str().unwrap(), "linkPages": true}));
    let rgb = red(&s);
    assert_eq!(rgb.model(), cms::Model::Rgb);
    let mut s = session_through(Some(cms::DEVICE_CMYK));
    exec(&mut s, "document.open", json!({"path": path.to_str().unwrap(), "linkPages": true, "colorMode": "cmyk"}));
    let through = |cmyk: Option<&str>| {
        let c = cms::for_document(None, cmyk);
        c.convert(&rgb, cms::Model::Cmyk, c.settings().intent)
    };
    assert_eq!(red(&s), through(None));
    assert_ne!(red(&s), through(Some(cms::DEVICE_CMYK)));
}

/// When the image that a placed document links to can't be read any more, new color settings leave the
/// placed document as it was drawn, in place of the small preview stored for the image. Once the image is
/// back and has been read in other settings, the settings it was gone for show its inks in their colors.
#[test]
fn a_placed_document_keeps_its_art_while_the_file_it_links_to_is_gone() {
    if !in_own_process("color_settings::a_placed_document_keeps_its_art_while_the_file_it_links_to_is_gone") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("placed-link-gone");
    let path = see_through_magenta(&dir);
    let working = on_white(working_magenta(&path));
    // The preview that the card stores has other colors than the settings it is placed in.
    exec(&mut session(), "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
    let card = linking_card(&dir, &path);
    exec(&mut session(), "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK}));
    let mut s = session();
    place_card(&mut s, &card);
    let mut r = Renderer::new();
    let shown = shown_in_the_middle(&mut r, &s);
    assert!(near_rgb(shown, working), "as placed: {shown:?}, not {working:?}");

    let away = dir.join("away.tif");
    std::fs::rename(&path, &away).unwrap();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
    let shown = shown_in_the_middle(&mut r, &s);
    assert!(near_rgb(shown, working), "without the image: {shown:?}, not {working:?}");

    std::fs::rename(&away, &path).unwrap();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::FOGRA51_CMYK}));
    shown_in_the_middle(&mut r, &s);
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
    let (shown, uncalibrated) = (shown_in_the_middle(&mut r, &s), on_white(UNCALIBRATED_MAGENTA));
    assert!(near_rgb(shown, uncalibrated), "with the image back: {shown:?}, not {uncalibrated:?}");
}

/// Two open documents with different CMYK profiles that place the same file each show its inks in their
/// own colors, whichever is placed and drawn first, and so do their stored previews of it.
#[test]
fn documents_with_different_profiles_show_one_placed_file_each_in_its_own_colors() {
    if !in_own_process("color_settings::documents_with_different_profiles_show_one_placed_file_each_in_its_own_colors") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("placed-in-two");
    let path = see_through_magenta(&dir);
    let working = working_magenta(&path);
    let card = linking_card(&dir, &path);
    let colors = |cmyk: Option<&str>| if cmyk.is_some() { UNCALIBRATED_MAGENTA } else { working };
    for (first, second) in OWN_AND_FRONT {
        let open = [first, second].map(|cmyk| {
            let mut s = session_through(cmyk);
            place_card(&mut s, &card);
            (s, colors(cmyk))
        });
        for (s, color) in &open {
            let images: Vec<_> = s.doc().unwrap().doc.images.values().collect();
            assert_eq!(images.len(), 1, "one stored file");
            let preview = images[0].proxy.as_ref().unwrap();
            let preview = image::load_from_memory(preview).unwrap().to_rgba8();
            let middle = preview.get_pixel(preview.width() / 2, preview.height() / 2).0;
            let (got, want) = ([middle[0], middle[1], middle[2]].map(i32::from), color.map(i32::from));
            assert!(near_rgb(got, want), "first: {first:?}, the preview: {got:?}, not {want:?}");
        }
        let mut r = Renderer::new();
        for round in 0..2 {
            for (s, color) in &open {
                let (shown, want) = (shown_in_the_middle(&mut r, s), on_white(*color));
                assert!(near_rgb(shown, want), "first: {first:?}, round {round}: {shown:?}, not {want:?}");
            }
        }
    }
}

/// The saved previews of the placed documents in the document in front, in paint order.
#[allow(clippy::unwrap_used, reason = "a test helper: a placed document without a preview fails the test")]
fn placed_previews(s: &Session) -> Vec<Vec<u8>> {
    let d = &s.doc().unwrap().doc;
    let mut previews = vec![];
    d.walk(|n| {
        if let vectorcraft_doc::NodeKind::PlacedDocument(p) = &n.kind {
            previews.push(d.images[&p.key].proxy.as_ref().unwrap().to_vec());
        }
    });
    previews
}

/// `document.open` with `linkPages` reads the pages with the working color settings, whatever profile
/// the document in front is assigned. The same file placed in that document shows its colors there,
/// whether it is placed before or after the file opens.
#[test]
fn linked_pages_open_in_the_same_colors_whatever_document_is_in_front() {
    if !in_own_process("color_settings::linked_pages_open_in_the_same_colors_whatever_document_is_in_front") {
        return;
    }
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    exec(&mut session(), "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "bpc": true}));
    let dir = fresh_dir("linked-pages-front");
    let file = pdf(&["0 1 0 0 k 0 0 100 50 re f", "1 0 0 0 k 0 0 100 50 re f"].map(|art| PdfPage::new(100.0, 50.0, art)), None);
    // Each case has a copy of the file of its own, since a file read before can be taken as it was read.
    let copy = |name: &str| {
        let path = dir.join(name);
        std::fs::write(&path, &file).unwrap();
        path.to_str().unwrap().to_string()
    };
    let open = |s: &mut Session, path: &str| {
        exec(s, "document.open", json!({"path": path, "linkPages": true, "cropTo": "crop"}));
        placed_previews(s)
    };
    let place = |s: &mut Session, path: &str| {
        exec(s, "file.place", json!({"path": path, "link": true, "page": 1, "crop": "crop"}));
        placed_previews(s)
    };
    let alone = open(&mut Session::new(), &copy("alone.pdf"));
    assert_eq!(alone.len(), 2);
    let in_front = place(&mut session_through(Some(cms::DEVICE_CMYK)), &copy("placed.pdf"));
    assert_eq!(in_front.len(), 1);
    assert!(in_front[0] != alone[0], "the assigned profile shows the inks in other colors");

    let path = copy("opened.pdf");
    assert!(open(&mut session_through(Some(cms::DEVICE_CMYK)), &path) == alone, "not colored by the document in front");
    assert!(place(&mut session_through(Some(cms::DEVICE_CMYK)), &path) == in_front, "placed after the file opened");

    let path = copy("placed-first.pdf");
    let mut s = session_through(Some(cms::DEVICE_CMYK));
    assert!(place(&mut s, &path) == in_front, "placed before the file opens");
    assert!(open(&mut s, &path) == alone, "opened after the file was placed");
}

/// The previews of pages opened with `linkPages` have the colors of the settings the document opens
/// with: those that Color Settings changed to after the file was read, and the profile that the answer
/// about a missing profile assigns.
#[test]
fn linked_pages_open_with_previews_in_the_color_settings_in_force() {
    if !in_own_process("color_settings::linked_pages_open_with_previews_in_the_color_settings_in_force") {
        return;
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open_asking};
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("linked-pages-settings");
    for (model, first, changed, art) in [
        ("cmyk", cms::GENERIC_CMYK, cms::DEVICE_CMYK, ["0 1 0 0 k 0 0 100 50 re f", "1 0 0 0 k 0 0 100 50 re f"]),
        ("rgb", cms::SRGB, cms::DISPLAY_P3, ["0.3 0.6 0.4 rg 0 0 100 50 re f", "0.6 0.4 0.3 rg 0 0 100 50 re f"]),
    ] {
        let working = |profile: &str| drop(exec(&mut session(), "edit.colorSettings", json!({model: profile, "bpc": true})));
        let file = pdf(&art.map(|art| PdfPage::new(100.0, 50.0, art)), None);
        // Each case has a copy of the file of its own, since a file read before can be taken as it was read.
        let copy = |name: &str| {
            let path = dir.join(format!("{model}-{name}"));
            std::fs::write(&path, &file).unwrap();
            path.to_str().unwrap().to_string()
        };
        let opened = |path: &str, choice: serde_json::Value| {
            let mut params = json!({"path": path, "linkPages": true});
            params.as_object_mut().unwrap().extend(choice.as_object().unwrap().clone());
            let mut s = Session::new();
            exec(&mut s, "document.open", params);
            placed_previews(&s)
        };
        working(changed);
        let want = opened(&copy("want.pdf"), json!({}));
        assert_eq!(want.len(), 2, "{model}");
        working(first);
        let old = opened(&copy("old.pdf"), json!({}));
        assert!(old[0] != want[0] && old[1] != want[1], "{model}: the two settings show the pages in different colors");

        let assigned = opened(&copy("assigned.pdf"), json!({"profileChoice": "assign", "assignProfile": changed}));
        assert!(assigned == want, "{model}: previews in the assigned profile");

        let path = copy("changed.pdf");
        let mut read = read_for_open_asking(&path, &file, Some(path.clone()), &json!({"linkPages": true}), false, false, false).unwrap();
        assert!(!read.read_left(), "{model}: read through");
        working(changed);
        assert!(read.read_left(), "{model}: to read again");
        read.finish_read().unwrap();
        assert!(!read.read_left(), "{model}: done");
        let mut s = Session::new();
        open_read(&mut s, read).unwrap();
        assert!(placed_previews(&s) == want, "{model}: previews in the changed settings");
    }
}

/// A linked CMYK file shown by one object through the document's profile and by another through its
/// own is saved, packaged and kept for recovery with a preview for each, so that both show their colors
/// once the file is gone.
#[test]
fn a_file_linked_through_two_profiles_is_saved_with_a_preview_for_each() {
    if !in_own_process("color_settings::a_file_linked_through_two_profiles_is_saved_with_a_preview_for_each") {
        return;
    }
    use vectorcraft_engine::cmd::recovery::MemoryStore;
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let dir = fresh_dir("linked-two-profiles");
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let magenta = [0.0, 1.0, 0.0, 0.0];
    let rgb8 = |c: [f32; 3]| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
    let working = cms::working();
    let (own, plain) = (rgb8(working.with_cmyk_icc(&icc).unwrap().cmyk_to_srgb(magenta, false)), rgb8(working.cmyk_to_srgb(magenta, false)));
    assert!(!near_rgb(own, plain), "the profiles differ: {own:?}, {plain:?}");
    let path = dir.join("magenta.tif");
    std::fs::write(&path, cmyk_tiff(300, [0, 255, 0, 0], Some(&icc))).unwrap();
    let linked_twice = || {
        let mut s = session();
        for policy in ["preserveNumbers", "preserveEmbedded"] {
            exec(&mut s, "edit.colorSettings", json!({"cmykPolicy": policy}));
            exec(&mut s, "file.place", json!({"path": path.to_str().unwrap(), "link": true}));
        }
        assert_eq!(s.doc().unwrap().doc.images.len(), 1, "both objects show one stored file");
        s
    };
    // Whether each object shows the inks through the file's profile, with the middle of its preview.
    let previews = |s: &Session| {
        let images = &s.doc().unwrap().doc.images;
        let mut shown: Vec<(bool, [i32; 3])> = image_nodes(s)
            .iter()
            .map(|n| {
                let vectorcraft_doc::NodeKind::Image(im) = &n.kind else { panic!("an image") };
                let preview = image::load_from_memory(images[&im.key].proxy.as_ref().expect("a preview")).unwrap().to_rgb8();
                (n.extras().embedded_profile, preview.get_pixel(preview.width() / 2, preview.height() / 2).0.map(i32::from))
            })
            .collect();
        shown.sort_unstable();
        shown
    };
    let check = |s: &Session, case: &str| {
        let shown = previews(s);
        assert_eq!(shown.len(), 2, "{case}");
        for ((through_own, color), (want_own, want)) in shown.into_iter().zip([(false, plain), (true, own)]) {
            assert_eq!(through_own, want_own, "{case}");
            assert!(near_rgb(color, want), "{case}, own profile: {want_own}: {color:?}, not {want:?}");
        }
    };
    let store = std::sync::Arc::new(MemoryStore::default());
    let mut lost = linked_twice();
    lost.recovery.set_store(store.clone());
    exec(&mut lost, "file.recovery.save", json!({}));
    drop(lost);

    let mut s = linked_twice();
    let document = dir.join("two.vectorcraft");
    exec(&mut s, "file.saveAs", json!({"path": document}));
    let package = json!({"folder": &*dir, "name": "packed", "copyLinks": false, "copyFonts": false, "report": false});
    exec(&mut s, "file.package", package);
    let packaged = dir.join("packed").join("two.vectorcraft");
    assert_eq!(s.doc().unwrap().doc.images.len(), 1, "saving leaves the open document as it is");
    let away = dir.join("away.tif");
    for gone in [true, false] {
        if gone {
            std::fs::rename(&path, &away).unwrap();
        } else {
            std::fs::rename(&away, &path).unwrap();
        }
        for (case, file) in [("saved", &document), ("packaged", &packaged)] {
            let mut opened = session();
            exec(&mut opened, "document.open", json!({"path": file}));
            check(&opened, &format!("{case}, gone: {gone}"));
        }
        if gone {
            let mut recovered = session();
            recovered.recovery.set_store(store.clone());
            exec(&mut recovered, "file.recovery.restore", json!({}));
            check(&recovered, "recovered");
        }
    }
}

/// A CMYK image converts without black-point compensation when a profile's black point can't be
/// measured, and the reply says so, in an image small enough to convert color by color and in a
/// larger one.
#[test]
fn an_image_converted_without_black_point_compensation_is_reported() {
    if !in_own_process("color_settings::an_image_converted_without_black_point_compensation_is_reported") {
        return;
    }
    const DEST: &str = "Test Image CMYK Without Measurable Black";
    let _g = settings();
    let _reset = ColorSettingsReset { profile: Some(DEST), paths: vec![] };
    cms::register_icc(&cmyk_without_measurable_black().unwrap(), Some(DEST.into())).unwrap();
    let source = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    for (bpc, side) in [(true, 16), (true, 300), (false, 16)] {
        let mut s = session();
        exec(&mut s, "edit.colorSettings", json!({"cmyk": DEST, "intent": "relative", "bpc": bpc, "cmykPolicy": "convert"}));
        let tiff = cmyk_tiff(side, [0, 255, 0, 0], Some(&source));
        let r = exec(&mut s, "file.place", json!({"name": "magenta.tif", "dataBase64": b64(&tiff)}));
        let images = &s.doc().unwrap().doc.images;
        assert_eq!(images.len(), 1, "{side}");
        assert!(images.values().all(|blob| blob.cmyk_icc_profile().is_none()), "{side}: converted");
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), usize::from(bpc), "{side}: {warnings:?}");
        for warning in warnings {
            assert!(warning.as_str().unwrap().contains("without black-point compensation"), "{side}: {warnings:?}");
        }
    }
}

/// The colors a color mask hides convert to the very numbers their pixels get, so a mask with
/// tolerance 0 hides the same pixels, also in an image of 16 bits a sample.
#[test]
fn hidden_colors_convert_to_the_numbers_of_their_pixels() {
    if !in_own_process("color_settings::hidden_colors_convert_to_the_numbers_of_their_pixels") {
        return;
    }
    let _g = settings();
    let color = |i: u32| [i * 17, 255 - i * 13, i * 7 + 60].map(|v| v as u8);
    // The bottom row stays visible: a mask that hides every pixel is refused.
    let bars = image::RgbImage::from_fn(16, 17, |x, y| image::Rgb(if y < 16 { color(x) } else { [128, 128, 128] }));
    let bars = image::DynamicImage::from(bars);
    for (depth, bars) in [("8-bit", bars.clone()), ("16-bit", bars.to_rgb16().into())] {
        hidden_colors_follow_their_pixels(&format!("mask-exact-colors-{depth}"), &bars, color);
    }
}

/// Columns of the 16 colors `color` gives, hidden at tolerance 0 in `bars`, are hidden after Embed
/// Image converts them.
#[allow(clippy::unwrap_used, reason = "a test helper: an image that can't be placed or read fails the test")]
fn hidden_colors_follow_their_pixels(tag: &str, bars: &image::DynamicImage, color: impl Fn(u32) -> [u8; 3]) {
    let dir = fresh_dir(tag);
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let path = dir.join("bars.png");
    std::fs::write(&path, tagged_png(bars, &icc)).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    let id = image_nodes(&s)[0].id;
    let colors: Vec<String> = (0..16).map(&color).map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}")).collect();
    let mask = json!({"background": "colors", "colors": colors, "contiguous": false, "tolerance": 0, "softness": 0, "ids": [id.0]});
    assert_eq!(exec(&mut s, "addon.image.colorMask", mask)["hidden"], 256);
    exec(&mut s, "links.embed", json!({"ids": [id.0]}));
    let doc = &s.doc().unwrap().doc;
    let node = doc.node(id).unwrap();
    let mask = vectorcraft_doc::Document::color_mask_of(node).unwrap();
    let own = match &node.kind {
        vectorcraft_doc::NodeKind::Image(image) => Some(&image.key),
        _ => None,
    };
    let read = |key: &str| image::load_from_memory(&doc.images[key].bytes).unwrap();
    let (stored, shown) = (read(own.unwrap()), read(&mask.key));
    assert_eq!(stored.color(), bars.color(), "{tag}: the depth is kept");
    let (stored, shown) = (stored.to_rgba8(), shown.to_rgba8());
    assert_eq!(mask.colors.len(), 16);
    assert_ne!(mask.colors[1], color(1), "{tag}: converted");
    for (x, hidden) in (0..).zip(&mask.colors) {
        assert_eq!(&stored.get_pixel(x, 0).0[..3], hidden, "{tag}: column {x}");
    }
    assert_eq!(shown.pixels().filter(|px| px.0[3] == 0).count(), 256, "{tag}: the same pixels stay hidden");
}

/// Embed Image converts the colors a color mask hides with the pixels, so the same pixels stay
/// hidden at a tolerance smaller than the change.
#[test]
fn a_color_mask_hides_the_same_pixels_after_embed_image_converts_them() {
    if !in_own_process("color_settings::a_color_mask_hides_the_same_pixels_after_embed_image_converts_them") {
        return;
    }
    let _g = settings();
    let dir = fresh_dir("masked-policy");
    let _reset = ColorSettingsReset { profile: None, paths: vec![dir.clone()] };
    std::fs::create_dir_all(&dir).unwrap();
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let img = image::RgbImage::from_fn(16, 16, |x, _| image::Rgb(if x < 8 { GREEN } else { [255, 255, 255] }));
    let path = dir.join("backdrop.png");
    std::fs::write(&path, tagged_png(&img.into(), &icc)).unwrap();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    let id = image_nodes(&s)[0].id;
    let mask = json!({"background": "colors", "colors": "#64a064", "tolerance": 1, "softness": 0, "ids": [id.0]});
    assert_eq!(exec(&mut s, "addon.image.colorMask", mask)["hidden"], 128);
    exec(&mut s, "links.embed", json!({"ids": [id.0]}));
    let doc = &s.doc().unwrap().doc;
    let mask = vectorcraft_doc::Document::color_mask_of(doc.node(id).unwrap()).unwrap();
    let own = green_through(&icc, &cms::working());
    assert_eq!(mask.colors.len(), 1);
    assert!(near_rgb(mask.colors[0].map(i32::from), own), "{:?}, not {own:?}", mask.colors);
    let shown = image::load_from_memory(&doc.images[&mask.key].bytes).unwrap().to_rgba8();
    assert_eq!([shown.get_pixel(0, 0).0[3], shown.get_pixel(15, 15).0[3]], [0, 255]);
}

/// A document can hold a linked image with a profile beside masked pixels and a key color in sRGB.
/// Embed Image reads that color in the image's own numbers before the policy acts on them, whether
/// the document has the image's pixels or its preview, so the same pixels stay hidden.
#[test]
fn embed_image_reads_a_key_color_in_srgb_in_the_numbers_of_the_image() {
    if !in_own_process("color_settings::embed_image_reads_a_key_color_in_srgb_in_the_numbers_of_the_image") {
        return;
    }
    use vectorcraft_doc::color_mask::{ColorMask, MaskBackground};
    use vectorcraft_doc::{Document, ImageBlob, NodeKind};

    let _g = settings();
    let dir = fresh_dir("older-mask-policy");
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let profile = cms::IccProfile::from_bytes(None, &icc).unwrap();
    let own = profile.from_srgb(GREEN.map(|v| f32::from(v) / 255.0), cms::Intent::RelativeColorimetric).unwrap();
    let own = <[f32; 3]>::try_from(own).unwrap().map(|v| (v * 255.0).round() as u8);
    assert!(!near_rgb(own.map(i32::from), GREEN.map(i32::from)), "the numbers differ by more than the mask's tolerance: {own:?}");
    let path = dir.join("backdrop.png");
    let bars = image::RgbImage::from_fn(16, 16, |x, _| image::Rgb(if x < 8 { own } else { [255; 3] }));
    std::fs::write(&path, tagged_png(&bars.into(), &icc)).unwrap();
    let mut masked = std::io::Cursor::new(vec![]);
    let clear = image::RgbaImage::from_fn(16, 16, |x, _| {
        let ([r, g, b], a) = if x < 8 { (GREEN, 0) } else { ([255; 3], 255) };
        image::Rgba([r, g, b, a])
    });
    clear.write_to(&mut masked, image::ImageFormat::Png).unwrap();
    let masked = ImageBlob::png(masked.into_inner());
    for (policy, preview) in [("off", false), ("off", true), ("convert", false), ("convert", true)] {
        let mut s = session();
        // Linked with the profile of its file.
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "preserveEmbedded"}));
        exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
        exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": policy}));
        let node = image_nodes(&s)[0].clone();
        let NodeKind::Image(im) = &node.kind else { panic!("an image") };
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if preview {
            let blob = d.images.get_mut(&im.key).unwrap();
            blob.bytes = std::sync::Arc::new(tagless_png());
            blob.proxy = Some(blob.bytes.clone());
        }
        d.images.insert(masked.content_key(), masked.clone());
        d.node_mut(node.id).unwrap().extras_mut().color_mask = Some(Box::new(ColorMask {
            key: masked.content_key(),
            from: im.key.clone(),
            background: MaskBackground::Colors,
            colors: vec![GREEN],
            contiguous: true,
            measure: Default::default(),
            tolerance: 0.5,
            softness: 0.0,
        }));
        let r = exec(&mut s, "links.embed", json!({"ids": [node.id.0]}));
        assert_eq!(r["embedded"], json!([node.id.0]), "{policy}, {preview}");
        let (_, pixels, kept) = only_image(&s);
        assert_eq!(kept, None, "{policy}, {preview}: the policy acted on the image");
        let doc = &s.doc().unwrap().doc;
        let mask = Document::color_mask_of(doc.node(node.id).unwrap()).unwrap();
        assert_eq!(mask.colors, [pixels.to_rgb8().get_pixel(0, 0).0], "{policy}, {preview}");
        let shown = image::load_from_memory(&doc.images[&mask.key].bytes).unwrap().to_rgba8();
        assert_eq!([shown.get_pixel(0, 0).0[3], shown.get_pixel(15, 15).0[3]], [0, 255], "{policy}, {preview}");
    }
}

/// A 2 × 2 white PNG without a profile.
#[allow(clippy::unwrap_used, reason = "a test helper: an image that can't be written fails the test")]
fn tagless_png() -> Vec<u8> {
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::from_pixel(2, 2, image::Rgb([255; 3])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}

/// A pasted bitmap and the pixels Replace Image embeds follow the policy as a placed image does,
/// and a converted image keeps the clipping path of the PSD file it was made from.
#[test]
fn pasted_and_replaced_images_follow_the_rgb_policy() {
    if !in_own_process("color_settings::pasted_and_replaced_images_follow_the_rgb_policy") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    let png = green_png(&icc);
    let own = green_through(&icc, &cms::working());
    let converted = |s: &Session, what: &str| {
        let (_, pixels, kept) = only_image(s);
        assert_eq!(kept, None, "{what}");
        for px in end_pixels(&pixels) {
            assert!(near_rgb(px, own), "{what}: {px:?}, not {own:?}");
        }
    };

    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    let r = exec(&mut s, "clipboard.importImage", json!({"dataBase64": b64(&png), "mime": "image/png"}));
    assert_eq!(r.get("warnings"), None);
    exec(&mut s, "edit.paste", json!({}));
    converted(&s, "pasted");

    // The clipboard keeps the image as it was copied: a document with another profile takes it from
    // there, not from the pixels converted for the document in front when it was copied.
    let mut s = session();
    exec(&mut s, "clipboard.importImage", json!({"dataBase64": b64(&png)}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
    exec(&mut s, "edit.paste", json!({}));
    let (_, pixels, kept) = only_image(&s);
    assert_eq!(kept.as_deref(), Some(&*cms::icc_bytes(cms::DISPLAY_P3).unwrap()));
    let in_p3 = green_through(&icc, &cms::for_document(Some(cms::DISPLAY_P3), None));
    assert!(!near_rgb(in_p3, own), "the documents differ: {in_p3:?}");
    for px in end_pixels(&pixels) {
        assert!(near_rgb(px, in_p3), "{px:?}, not {in_p3:?}");
    }

    let mut s = session();
    let red = tagged_png(&image::RgbImage::from_pixel(8, 8, image::Rgb([255, 0, 0])).into(), &cms::icc_bytes(cms::SRGB).unwrap());
    exec(&mut s, "file.place", json!({"name": "red.png", "dataBase64": b64(&red)}));
    let id = image_nodes(&s)[0].id;
    let r = exec(&mut s, "links.replaceEmbedded", json!({"ids": [id.0], "dataBase64": b64(&png)}));
    assert_eq!(r.get("warnings"), None);
    converted(&s, "replaced");

    let path = serde_json::to_string(&craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 40.0, 40.0))).unwrap();
    let clipped = vectorcraft_render::encode::png::with_text(png, &[("VectorCraft clip", path.as_str().into())]);
    let mut s = session();
    let r = exec(&mut s, "file.place", json!({"name": "clipped.png", "dataBase64": b64(&clipped)}));
    assert!(r["image"].is_u64(), "in a clip group: {r}");
    converted(&s, "clipped");
    let (blob, ..) = only_image(&s);
    assert!(blob.bytes.windows(path.len()).any(|w| w == path.as_bytes()), "the PNG keeps its clipping path");
}

/// The pixels of an image that a paste, or an embed read ahead of its command, converts again are in
/// the renderers' image store before a frame draws them.
#[test]
fn converted_images_are_kept_before_they_are_drawn() {
    if !in_own_process("color_settings::converted_images_are_kept_before_they_are_drawn") {
        return;
    }
    let _g = settings();
    let _reset = ColorSettingsReset { profile: None, paths: vec![] };
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    // Colors no other test has, since every test shares the store.
    let png = |color: [u8; 3]| tagged_png(&image::RgbImage::from_pixel(41, 23, image::Rgb(color)).into(), &icc);

    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    exec(&mut s, "clipboard.importImage", json!({"dataBase64": b64(&png([37, 141, 113]))}));
    exec(&mut s, "file.new", json!({"width": 100, "height": 100}));
    exec(&mut s, "edit.assignProfile", json!({"rgb": cms::DISPLAY_P3}));
    exec(&mut s, "edit.paste", json!({}));
    let (blob, _, kept) = only_image(&s);
    assert_eq!(kept.as_deref(), Some(&*cms::icc_bytes(cms::DISPLAY_P3).unwrap()), "converted for this document");
    assert!(vectorcraft_render::image_cached(&blob), "pasted");

    let dir = fresh_dir("policy-embed-kept");
    let path = dir.join("wide.png");
    std::fs::write(&path, png([113, 141, 37])).unwrap();
    let mut s = session();
    exec(&mut s, "file.place", json!({"path": path.to_str().unwrap()}));
    let read = s.prepare_embed(&json!({})).unwrap().read().unwrap();
    s.hand_in_embed(Some(read));
    exec(&mut s, "links.embed", json!({}));
    let (blob, _, kept) = only_image(&s);
    assert_eq!(kept, None, "converted into the working space");
    assert!(vectorcraft_render::image_cached(&blob), "embedded");
}

/// The dimension options a test draws with: red lines, blue extension lines and a green label.
fn dimension_options(precision: u32, line: [u8; 3]) -> serde_json::Value {
    json!({"precision": precision, "lineColor": line, "extensionColor": [0, 0, 255], "textColor": [0, 160, 0]})
}

/// A dimension of a new line in a new CMYK document.
fn cmyk_dimension(s: &mut Session) -> (vectorcraft_doc::NodeId, vectorcraft_doc::NodeId) {
    exec(s, "file.new", json!({"width": 600, "height": 500, "colorMode": "cmyk"}));
    let line = id_of(&exec(s, "shape.line", json!({"x1": 100, "y1": 100, "x2": 172, "y2": 100})));
    let edge = json!({"node": line.0, "subpath": 0, "segment": 0});
    let dim = id_of(&exec(s, "dimension.create", json!({"source": {"kind": "segment", "edge": edge}, "options": dimension_options(2, [255, 0, 0])})));
    (line, dim)
}

fn dimension_recipe(s: &Session, id: vectorcraft_doc::NodeId) -> Result<&vectorcraft_doc::dimension::Dimension, &'static str> {
    let doc = s.doc().map_err(|_| "the test session has no active document")?;
    let node = doc.doc.node(id).ok_or("the dimension object is missing")?;
    node.extras().dimension.as_deref().ok_or("the dimension recipe is missing")
}

/// The solid colors of a dimension's art, part by part: strokes, fills and the label's characters.
fn dimension_inks(s: &Session, id: vectorcraft_doc::NodeId) -> Result<Vec<Color>, &'static str> {
    let doc = s.doc().map_err(|_| "the test session has no active document")?;
    let node = doc.doc.node(id).ok_or("the dimension object is missing")?;
    let mut v = Vec::new();
    node.walk(&mut |n| {
        v.extend([n.appearance.fill_paint(), n.appearance.stroke_paint()].iter().filter_map(|p| p.color()));
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            v.extend(t.runs.iter().filter_map(|r| r.style.fill.color()));
        }
    });
    Ok(v)
}

/// `rgb` separated through the active color settings.
fn separated(rgb: [u8; 3]) -> Color {
    let active = cms::active();
    active.convert(&Color::rgb8(rgb[0], rgb[1], rgb[2]), cms::Model::Cmyk, active.settings().intent)
}

fn separated_in(s: &Session, rgb: [u8; 3]) -> Result<Color, &'static str> {
    let doc = s.doc().map_err(|_| "the test session has no active document")?;
    let context = vectorcraft_engine::cmd::colormgmt::doc_cms(&doc.doc);
    Ok(cms::with_active(context, || separated(rgb)))
}

#[test]
fn a_dimension_pasted_from_rgb_keeps_its_separated_inks() -> Result<(), &'static str> {
    if !in_own_process("color_settings::a_dimension_pasted_from_rgb_keeps_its_separated_inks") {
        return Ok(());
    }
    let _g = restored_settings();
    let mut s = session();
    let red = [255, 0, 0];
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK}));
    exec(&mut s, "file.new", json!({"width": 600, "height": 500, "colorMode": "rgb"}));
    let dim = id_of(&exec(&mut s, "dimension.create", json!({"a": [100, 100], "b": [172, 100], "options": dimension_options(2, red)})));
    assert!(dimension_recipe(&s, dim)?.inks.line.is_none());
    select(&mut s, &[dim]);
    exec(&mut s, "edit.copy", json!({}));

    exec(&mut s, "file.new", json!({"width": 600, "height": 500, "colorMode": "cmyk"}));
    let pasted = exec(&mut s, "edit.paste", json!({}));
    let dim = vectorcraft_doc::NodeId(pasted["ids"][0].as_u64().ok_or("the paste returned no object")?);
    let drawn = dimension_inks(&s, dim)?;
    let separated = separated_in(&s, red)?;
    assert!(drawn.contains(&separated), "paste separates the drawn red");
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::FOGRA51_CMYK}));
    assert_ne!(separated_in(&s, red)?, separated);
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(4, red)}));
    assert_eq!(dimension_inks(&s, dim)?, drawn);
    Ok(())
}

#[test]
fn a_dimension_keeps_its_inks_when_opened_as_cmyk() -> Result<(), &'static str> {
    if !in_own_process("color_settings::a_dimension_keeps_its_inks_when_opened_as_cmyk") {
        return Ok(());
    }
    let _g = restored_settings();
    let mut s = session();
    let red = [255, 0, 0];
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK}));
    exec(&mut s, "file.new", json!({"width": 600, "height": 500, "colorMode": "rgb"}));
    let dim = id_of(&exec(&mut s, "dimension.create", json!({"a": [100, 100], "b": [172, 100], "options": dimension_options(2, red)})));
    let dir = fresh_dir("dimension-converted-on-open");
    let path = dir.join("dimension.vectorcraft");
    let doc = s.doc().map_err(|_| "the test session has no active document")?;
    std::fs::write(&path, vectorcraft_format::save(&doc.doc, false)).unwrap();

    exec(&mut s, "document.open", json!({"path": path, "colorMode": "cmyk"}));
    let drawn = dimension_inks(&s, dim)?;
    let separated = separated_in(&s, red)?;
    assert!(drawn.contains(&separated));
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::FOGRA51_CMYK}));
    assert_ne!(separated_in(&s, red)?, separated);
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(4, red)}));
    assert_eq!(dimension_inks(&s, dim)?, drawn);
    Ok(())
}

/// A CMYK document with RGB dimensions has them separated as it is read, and again when Color Settings
/// changed before it opens: it opens as it does when it is read after the change.
#[test]
fn a_redrawn_dimension_follows_color_settings_changed_before_it_opens() -> Result<(), &'static str> {
    if !in_own_process("color_settings::a_redrawn_dimension_follows_color_settings_changed_before_it_opens") {
        return Ok(());
    }
    use vectorcraft_engine::cmd::fileio::{open_read, read_for_open};
    let _g = restored_settings();
    let mut s = session();
    let red = [255, 0, 0];
    exec(&mut s, "file.new", json!({"width": 600, "height": 500, "colorMode": "rgb"}));
    let dim = id_of(&exec(&mut s, "dimension.create", json!({"a": [100, 100], "b": [172, 100], "options": dimension_options(2, red)})));
    let mut doc = (*s.doc().map_err(|_| "the test session has no active document")?.doc).clone();
    doc.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let bytes = vectorcraft_format::save(&doc, false);

    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK}));
    let mut read = read_for_open("dimension.vectorcraft", &bytes, None, &json!({}), false, false).unwrap();
    assert!(!read.read_left());
    let before = separated(red);
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::FOGRA51_CMYK}));
    assert!(read.read_left());
    read.finish_read().unwrap();
    assert!(!read.read_left());
    open_read(&mut s, read).unwrap();
    let drawn = dimension_inks(&s, dim)?;
    let now = separated_in(&s, red)?;
    assert_ne!(now, before);
    assert!(drawn.contains(&now) && !drawn.contains(&before), "{drawn:?}");
    Ok(())
}

/// Dimension edits retain unchanged inks and separate changed colors through the active settings,
/// including extension colors changed while the lines are hidden.
#[test]
fn a_dimension_keeps_its_inks_when_the_color_settings_change() -> Result<(), &'static str> {
    if !in_own_process("color_settings::a_dimension_keeps_its_inks_when_the_color_settings_change") {
        return Ok(());
    }
    let _g = restored_settings();
    let mut s = session();
    let (line, dim) = cmyk_dimension(&mut s);
    let drawn = dimension_inks(&s, dim)?;
    let (red, blue) = (separated([255, 0, 0]), separated([0, 0, 255]));
    assert!(drawn.contains(&red) && drawn.contains(&blue) && drawn.contains(&separated([0, 160, 0])), "{drawn:?}");

    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::FOGRA51_CMYK}));
    assert_ne!(separated([255, 0, 0]), red, "the new CMYK space separates red into other inks");
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(3, [255, 0, 0])}));
    assert_eq!(dimension_inks(&s, dim)?, drawn, "a new precision keeps the inks");
    select(&mut s, &[line]);
    let before = dimension_recipe(&s, dim)?.a;
    exec(&mut s, "object.move", json!({"dx": 20, "dy": 0}));
    assert_eq!(dimension_recipe(&s, dim)?.a, before + craft_geom::Vec2::new(20.0, 0.0));
    assert_eq!(dimension_inks(&s, dim)?, drawn, "following the measured art keeps the inks");
    // The dimension line sent behind its extension lines keeps its own ink when it is drawn again.
    let parts: Vec<vectorcraft_doc::NodeId> = s.doc().unwrap().doc.node(dim).unwrap().children().unwrap().iter().map(|n| n.id).collect();
    let main = *parts.iter().find(|id| s.doc().unwrap().doc.node(**id).unwrap().appearance.stroke_paint().color() == Some(red)).unwrap();
    assert_ne!(parts.first(), Some(&main), "the dimension line starts above an extension line");
    select(&mut s, &[main]);
    exec(&mut s, "object.arrange.sendToBack", json!({}));
    assert_eq!(s.doc().unwrap().doc.node(dim).unwrap().children().unwrap().first().map(|n| n.id), Some(main));
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(2, [255, 0, 0])}));
    let count = |v: &[Color], c: Color| v.iter().filter(|x| **x == c).count();
    let again = dimension_inks(&s, dim)?;
    assert_eq!(again.len(), drawn.len());
    for c in &drawn {
        assert_eq!(count(&again, *c), count(&drawn, *c), "{c:?} in {again:?}");
    }
    // Moving the dimension on its own, and hiding its extension lines and showing them again.
    select(&mut s, &[dim]);
    let bounds = |s: &Session| {
        let node = s.doc().unwrap().doc.node(dim).unwrap();
        node.children().unwrap().iter().find(|n| n.appearance.stroke_paint().color() == Some(red)).unwrap().geometric_bounds().unwrap()
    };
    let before = bounds(&s);
    exec(&mut s, "object.move", json!({"dx": 0, "dy": 15}));
    assert_eq!(dimension_inks(&s, dim)?, drawn, "moving the dimension keeps the inks");
    assert!((bounds(&s).y0 - before.y0 - 15.0).abs() < 1e-6, "the dimension art moved down 15 pt");
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(3, [255, 0, 0])}));
    assert_eq!(dimension_inks(&s, dim)?, drawn, "changing precision after the move keeps the inks");
    let mut hidden = dimension_options(3, [255, 0, 0]);
    hidden["hideExtensions"] = json!(true);
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": hidden}));
    assert_eq!(dimension_inks(&s, dim)?.iter().filter(|c| **c == blue).count(), 0, "the extension lines are hidden");
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(3, [255, 0, 0])}));
    assert_eq!(dimension_inks(&s, dim)?, drawn, "extension lines shown again keep their inks");

    // A new line color separates through the active settings. The other colors keep their inks.
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(3, [255, 128, 0])}));
    let changed = dimension_inks(&s, dim)?;
    let orange = separated([255, 128, 0]);
    assert!(changed.contains(&orange) && !changed.contains(&red), "{changed:?}");
    let kept: Vec<Color> = drawn.iter().copied().filter(|c| *c != red).collect();
    assert_eq!(changed.iter().copied().filter(|c| *c != orange).collect::<Vec<_>>(), kept, "the extension and label inks are kept");

    let mut options = dimension_options(3, [255, 128, 0]);
    options["hideExtensions"] = json!(true);
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": options}));
    let magenta = separated([255, 0, 255]);
    options["extensionColor"] = json!([255, 0, 255]);
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": options}));
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK}));
    assert_ne!(separated([255, 0, 255]), magenta);
    options["hideExtensions"] = json!(false);
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": options}));
    assert_eq!(count(&dimension_inks(&s, dim)?, magenta), count(&drawn, blue), "the extensions keep the ink set while hidden");
    Ok(())
}

/// A profile conversion updates the CMYK inks used when the dimension is redrawn.
#[test]
fn a_dimension_keeps_its_inks_after_profile_conversion() -> Result<(), &'static str> {
    if !in_own_process("color_settings::a_dimension_keeps_its_inks_after_profile_conversion") {
        return Ok(());
    }
    let _g = restored_settings();
    let dir = fresh_dir("dimension-profile-conversion");
    std::fs::create_dir_all(&dir).unwrap();
    let tagged = dir.join("tagged.vectorcraft");
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK}));
    let (_, dim) = cmyk_dimension(&mut s);
    let original = dimension_inks(&s, dim)?;
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK}));
    exec(&mut s, "file.saveAs", json!({"path": tagged.to_str().unwrap()}));

    let (r, mut converted) = open_with(&tagged, json!({"profileChoice": "convert"}));
    assert_eq!(r.unwrap()["profileChoice"]["choice"], "convert");
    let inks = dimension_inks(&converted, dim)?;
    assert_ne!(inks, original, "the profile conversion changes the inks");
    exec(&mut converted, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(3, [255, 0, 0])}));
    assert_eq!(dimension_inks(&converted, dim)?, inks, "a new precision keeps the converted inks");
    Ok(())
}

/// Hidden extension lines use their converted saved ink when shown again.
#[test]
fn hidden_dimension_extensions_keep_their_ink_after_profile_conversion() -> Result<(), &'static str> {
    if !in_own_process("color_settings::hidden_dimension_extensions_keep_their_ink_after_profile_conversion") {
        return Ok(());
    }
    let _g = restored_settings();
    let dir = fresh_dir("dimension-hidden-profile-conversion");
    std::fs::create_dir_all(&dir).unwrap();
    let tagged = dir.join("tagged.vectorcraft");
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK}));
    let (_, dim) = cmyk_dimension(&mut s);
    let mut options = dimension_options(2, [255, 0, 0]);
    options["hideExtensions"] = json!(true);
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": options}));
    let original = dimension_recipe(&s, dim)?.inks.extension.unwrap().color;
    assert!(!dimension_inks(&s, dim)?.contains(&original), "the extension lines are hidden");
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK}));
    exec(&mut s, "file.saveAs", json!({"path": tagged.to_str().unwrap()}));

    let (r, mut converted) = open_with(&tagged, json!({"profileChoice": "convert"}));
    assert_eq!(r.unwrap()["profileChoice"]["choice"], "convert");
    let extension = dimension_recipe(&converted, dim)?.inks.extension.unwrap().color;
    assert_ne!(extension, original, "the profile conversion changes the hidden extension ink");
    options["hideExtensions"] = json!(false);
    exec(&mut converted, "dimension.update", json!({"ids": [dim.0], "options": options}));
    assert_eq!(dimension_inks(&converted, dim)?.iter().filter(|c| **c == extension).count(), 2, "both extension lines use the converted saved ink");
    Ok(())
}

/// A black dimension line starts at 100% K and keeps its converted ink on redraw.
#[test]
fn a_black_dimension_line_keeps_its_ink_after_profile_conversion() -> Result<(), &'static str> {
    if !in_own_process("color_settings::a_black_dimension_line_keeps_its_ink_after_profile_conversion") {
        return Ok(());
    }
    let _g = restored_settings();
    let dir = fresh_dir("dimension-black-profile-conversion");
    std::fs::create_dir_all(&dir).unwrap();
    let tagged = dir.join("tagged.vectorcraft");
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK, "intent": "relative", "bpc": true}));
    let (_, dim) = cmyk_dimension(&mut s);
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(2, [0, 0, 0])}));
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let black_index = dimension_inks(&s, dim)?.iter().position(|c| *c == black).expect("the black line starts at 100% K");
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::DEVICE_CMYK}));
    exec(&mut s, "file.saveAs", json!({"path": tagged.to_str().unwrap()}));

    let (r, mut converted) = open_with(&tagged, json!({"profileChoice": "convert"}));
    assert_eq!(r.unwrap()["profileChoice"]["choice"], "convert");
    let inks = dimension_inks(&converted, dim)?;
    assert_ne!(inks[black_index], black, "the conversion changes the black line's ink");
    exec(&mut converted, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(3, [0, 0, 0])}));
    assert_eq!(dimension_inks(&converted, dim)?, inks, "a new precision keeps the converted black ink");
    Ok(())
}

/// Assign Profile leaves a dimension's inks as they are too, and Apply to All keeps the inks of
/// the colors the style shares with the dimension it restyles.
#[test]
fn a_dimension_keeps_its_inks_after_assign_profile_and_apply_to_all() -> Result<(), &'static str> {
    if !in_own_process("color_settings::a_dimension_keeps_its_inks_after_assign_profile_and_apply_to_all") {
        return Ok(());
    }
    let _g = restored_settings();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK}));
    let (_, dim) = cmyk_dimension(&mut s);
    let drawn = dimension_inks(&s, dim)?;
    let red = separated_in(&s, [255, 0, 0])?;
    exec(&mut s, "edit.assignProfile", json!({"cmyk": cms::FOGRA51_CMYK}));
    assert_ne!(separated_in(&s, [255, 0, 0])?, red, "the assigned profile separates red into other inks");
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(4, [255, 0, 0])}));
    assert_eq!(dimension_inks(&s, dim)?, drawn, "a new precision keeps the inks");

    let line = id_of(&exec(&mut s, "shape.line", json!({"x1": 100, "y1": 200, "x2": 172, "y2": 200})));
    let edge = json!({"node": line.0, "subpath": 0, "segment": 0});
    let mut options = dimension_options(4, [255, 0, 0]);
    options["textColor"] = json!([255, 0, 255]);
    let other = id_of(&exec(&mut s, "dimension.create", json!({"source": {"kind": "segment", "edge": edge}, "options": options})));
    let first_inks = dimension_recipe(&s, dim)?.inks;
    let other_inks = dimension_recipe(&s, other)?.inks;
    assert_ne!(other_inks.line.unwrap().color, first_inks.line.unwrap().color);
    assert_ne!(other_inks.extension.unwrap().color, first_inks.extension.unwrap().color);
    let mut expected = dimension_inks(&s, other)?;
    let old_text = other_inks.text.unwrap().color;
    let new_text = separated_in(&s, [0, 160, 0])?;
    assert_ne!(new_text, old_text);
    assert_ne!(new_text, first_inks.text.unwrap().color);
    assert!(expected.contains(&old_text));
    for color in &mut expected {
        if *color == old_text {
            *color = new_text;
        }
    }

    exec(&mut s, "dimension.applyToAll", json!({"id": dim.0}));
    assert_eq!(dimension_inks(&s, dim)?, drawn, "Apply to All with the same colors keeps the inks");
    let applied = dimension_recipe(&s, other)?.inks;
    assert_eq!(applied.line, other_inks.line);
    assert_eq!(applied.extension, other_inks.extension);
    assert_eq!(dimension_inks(&s, other)?, expected, "only the label takes a new ink");

    let doc = &s.doc().unwrap().doc;
    let inks = |d: &vectorcraft_doc::Document| d.node(dim).unwrap().extras().dimension.as_ref().unwrap().inks;
    assert_eq!(inks(doc).line.map(|ink| ink.color), Some(red));
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(inks(&back), inks(doc), "the native file keeps the dimension's CMYK colors");
    Ok(())
}

/// An older CMYK document's RGB dimensions separate through its assigned profile on open.
#[test]
fn an_rgb_dimension_in_an_old_cmyk_document_uses_its_assigned_profile() -> Result<(), &'static str> {
    if !in_own_process("color_settings::an_rgb_dimension_in_an_old_cmyk_document_uses_its_assigned_profile") {
        return Ok(());
    }
    let _g = restored_settings();
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK}));
    let (_, dim) = cmyk_dimension(&mut s);
    let before = separated_in(&s, [255, 0, 0])?;
    let mut old = (*s.doc().unwrap().doc).clone();
    old.color_profiles.cmyk = Some(cms::FOGRA51_CMYK.into());
    let node = old.node_mut(dim).unwrap();
    node.extras_mut().dimension.as_deref_mut().unwrap().inks = Default::default();
    vectorcraft_doc::inks::map_node_colors(node, &mut |c, _| {
        let [r, g, b] = c.to_rgb();
        Color::Rgb { r, g, b }
    });

    s.add_document(old, None);
    let red = separated_in(&s, [255, 0, 0])?;
    assert_ne!(red, before, "the assigned profile separates red into other inks");
    let drawn = dimension_inks(&s, dim)?;
    assert!(drawn.contains(&red) && !drawn.contains(&before), "{drawn:?}");
    exec(&mut s, "dimension.update", json!({"ids": [dim.0], "options": dimension_options(3, [255, 0, 0])}));
    assert_eq!(dimension_inks(&s, dim)?, drawn, "a new precision keeps the assigned-profile inks");
    Ok(())
}
