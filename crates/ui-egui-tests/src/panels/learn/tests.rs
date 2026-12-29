use std::collections::HashSet;

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::{Practice, Tab, View, catalog, samples, show};
use crate::VectorcraftApp;

include!("../../../../ui-egui/src/tests/support/panels/learn/tests.rs");

/// Every skill has tutorials and every tutorial steps; ids are unique; every tool and command a
/// step names exists.
#[test]
fn the_catalog_is_valid() {
    let mut skills = HashSet::new();
    let mut tutorials = HashSet::new();
    assert!(!catalog::SKILLS.is_empty());
    for skill in catalog::SKILLS {
        assert!(skills.insert(skill.id), "skill id {} is used twice", skill.id);
        assert!(!skill.title.is_empty() && !skill.tutorials.is_empty(), "skill {} is empty", skill.id);
        for tutorial in skill.tutorials {
            assert!(tutorials.insert(tutorial.id), "tutorial id {} is used twice", tutorial.id);
            assert!(!tutorial.title.is_empty() && !tutorial.steps.is_empty(), "tutorial {} is empty", tutorial.id);
            for step in tutorial.steps {
                assert!(step.text.ends_with('.'), "{}: {:?}", tutorial.id, step.text);
                let brackets = step.text.matches(['[', ']']).count();
                if let Some(tool) = step.tool {
                    let info = vectorcraft_tools::catalog::tool_info(tool);
                    assert!(info.is_some(), "{}: no tool {tool}", tutorial.id);
                    // The step's link names the tool it locates, once.
                    let name = step.tool_name().map(|(_, name, _)| name);
                    assert!(
                        brackets == 2 && name.zip(info).is_some_and(|(n, t)| n.eq_ignore_ascii_case(t.label)),
                        "{}: {:?}",
                        tutorial.id,
                        step.text
                    );
                } else {
                    assert_eq!(brackets, 0, "{}: {:?} links no tool", tutorial.id, step.text);
                }
                if let Some(cmd) = step.command {
                    let known =
                        crate::menus::UI_COMMANDS.iter().any(|c| c.0 == cmd) || vectorcraft_engine::cmd::command_specs().iter().any(|c| c.id == cmd);
                    assert!(known, "{}: no command {cmd}", tutorial.id);
                }
            }
        }
    }
}

/// Localized tutorial content and search share the catalog, while the Learn commands keep their English payloads.
#[test]
fn spanish_tutorials_keep_their_links_ids_and_search_results() {
    use crate::i18n::{Lang, LangExt as _, tr};
    let es = Lang::from_code("es").unwrap();
    for skill in catalog::SKILLS {
        assert_ne!(tr(es, skill.title), skill.title);
        for tutorial in skill.tutorials {
            assert_ne!(tr(es, tutorial.title), tutorial.title);
            for step in tutorial.steps {
                let text = tr(es, step.text);
                assert_ne!(text, step.text);
                assert_eq!(text.matches(['[', ']']).count(), if step.tool.is_some() { 2 } else { 0 });
            }
        }
    }
    let mut app = app();
    let (skill, tutorial) = catalog::tutorial("draw-and-color").unwrap();
    crate::i18n::set_current(es);
    let shown_link = tutorial.steps[0].shown_tool_name().map(|(_, name, _)| name.to_owned());
    let shown_plain = tutorial.steps[0].shown_plain();
    let found = app.run("help.discover.search", json!({"query": tr(es, tutorial.title)}));
    let opened = app.run("learn.show", json!({"tutorial": tutorial.id}));
    let english_search = app.run("help.discover.search", json!({"query": tutorial.title}));
    crate::i18n::set_current(Lang::EN);
    let refreshed = app.run("help.discover.back", json!({})).unwrap();
    assert_eq!(shown_link.as_deref(), Some("herramienta Rectángulo"));
    assert_eq!(shown_plain, "Elige la herramienta Rectángulo en la barra de herramientas.");
    let opened = opened.unwrap();
    assert_eq!(opened["title"], tutorial.title);
    assert_eq!(opened["steps"][0], "Choose the Rectangle tool in the toolbar.");
    assert_eq!(opened["steps"], json!(tutorial.steps.iter().map(catalog::Step::plain).collect::<Vec<_>>()));
    let hit = |results: Value| {
        results["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|hit| hit["kind"] == "tutorial" && hit["id"] == tutorial.id)
            .cloned()
            .expect("tutorial result")
    };
    for results in [found.unwrap(), english_search.unwrap()] {
        let result = hit(results);
        assert_eq!(result["label"], tr(es, tutorial.title));
        assert_eq!(result["path"][0], tr(es, skill.title));
    }
    let refreshed = hit(refreshed);
    assert_eq!(refreshed["label"], tutorial.title);
    assert_eq!(refreshed["path"][0], skill.title);
}

/// Every tutorial has one sample of its own, in the catalog's order, each one small and read
/// without warnings into art of its own.
#[test]
fn every_tutorial_has_its_own_readable_sample() {
    let ids: Vec<&str> = catalog::SKILLS.iter().flat_map(|s| s.tutorials.iter().map(|t| t.id)).collect();
    let sampled: Vec<&str> = samples::SAMPLES.iter().map(|(id, _)| *id).collect();
    assert_eq!(sampled, ids, "one sample for each tutorial, in the catalog's order");
    let mut texts = HashSet::new();
    for (id, svg) in samples::SAMPLES {
        assert!(svg.len() <= samples::MAX_SAMPLE_BYTES, "{id}: {} bytes", svg.len());
        assert!(texts.insert(*svg), "{id} reuses another tutorial's sample");
        let loaded = vectorcraft_engine::cmd::fileio::load(&format!("{id}.svg"), svg.as_bytes()).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(loaded.warnings.is_empty(), "{id}: {:?}", loaded.warnings);
        let mut art = 0;
        loaded.doc.walk(|n| art += usize::from(!n.is_layer()));
        assert!(art > 0, "{id} has no art");
    }
}

/// Next Up stays in the tutorial's skill: a skill's last tutorial, the catalog's last one
/// included, has no next tutorial.
#[test]
fn the_next_tutorial_is_the_next_one_in_the_same_skill() {
    for skill in catalog::SKILLS {
        for pair in skill.tutorials.windows(2) {
            assert_eq!(catalog::next(pair[0].id).map(|t| t.id), Some(pair[1].id));
        }
        let last = skill.tutorials.last().unwrap();
        assert!(catalog::next(last.id).is_none(), "{} is the last of {}", last.id, skill.id);
    }
    assert!(catalog::next("nope").is_none());
}

/// In a panel as narrow as a docked one, the Quick skill guide card's description wraps inside the
/// card: it ends within the card and within the clip it is painted under.
#[test]
fn the_quick_skill_guide_description_wraps_inside_its_card() {
    let detail = "Short hands-on tutorials for the essential tools, grouped by skill. Choose a skill to see its tutorials.";
    let panel = crate::tests::panel_harness::Panel::new(app(), show);
    let card = panel.rect("Quick skill guide");
    let runs = panel.painted(detail);
    let clips = panel.painted_clips(detail);
    assert_eq!(runs.len(), 1, "the card paints its description once");
    assert!(runs[0].max.x <= card.max.x, "the description {:?} ends inside the card {card:?}", runs[0]);
    assert!(runs[0].max.x <= clips[0].max.x, "the description {:?} ends inside its clip {:?}", runs[0], clips[0]);
}

/// In a panel too narrow for both tabs, the More tabs menu lists the Skills tab by name and opens it.
#[test]
fn the_more_tabs_menu_opens_the_skills_tab() {
    let mut panel = crate::tests::panel_harness::Panel::new(app(), show);
    assert_eq!(panel.app().ui.learn.tab, Tab::ForYou);
    panel.pick_hidden_tab("Skills");
    assert_eq!(panel.app().ui.learn.tab, Tab::Skills);
}

/// `learn.markStep` marks a step done by default and with `complete: true`, clears it with `false`,
/// and answers what it did; a bad param is an error and changes nothing.
#[test]
fn learn_mark_step_checks_its_params() {
    let mut app = app();
    let open = "open the practice sample of `gradient` first (see learn.openSample)";
    assert_eq!(app.run("learn.markStep", json!({"tutorial": "gradient", "step": 0})).unwrap_err(), open);
    assert!(app.ui.learn_progress.is_empty());
    app.run("learn.openSample", json!({"tutorial": "gradient"})).unwrap();
    assert_eq!(
        app.run("learn.markStep", json!({"tutorial": "gradient", "step": 0})).unwrap(),
        json!({"tutorial": "gradient", "step": 0, "complete": true})
    );
    let before = app.ui.learn_progress.clone();
    let missing = "missing `step` (see learn.show)";
    let range = "`step` must be a step number from 0 to 2";
    for (params, error) in [
        (json!({"tutorial": "gradient"}), missing),
        (json!({"tutorial": "gradient", "step": null}), missing),
        (json!({"tutorial": "gradient", "step": 3}), range),
        (json!({"tutorial": "gradient", "step": -1}), range),
        (json!({"tutorial": "gradient", "step": 1.5}), range),
        (json!({"tutorial": "gradient", "step": "1"}), range),
        (json!({"tutorial": "gradient", "step": u64::MAX}), range),
        (json!({"tutorial": "gradient", "step": 1, "complete": "yes"}), "`complete` must be true or false"),
        (json!({"tutorial": "nope", "step": 1}), "unknown tutorial `nope` (see learn.list)"),
        (json!({"step": 1}), "missing `tutorial` (see learn.list)"),
    ] {
        assert_eq!(app.run("learn.markStep", params.clone()).unwrap_err(), error, "{params}");
        assert_eq!(app.ui.learn_progress, before, "{params}");
    }
    let r = app.run("learn.markStep", json!({"tutorial": "gradient", "step": 2, "complete": null})).unwrap();
    assert_eq!(r, json!({"tutorial": "gradient", "step": 2, "complete": true}));
    let r = app.run("learn.markStep", json!({"tutorial": "gradient", "step": 0, "complete": false})).unwrap();
    assert_eq!(r, json!({"tutorial": "gradient", "step": 0, "complete": false}));
    let r = app.run("learn.markStep", json!({"tutorial": "gradient", "step": 0, "complete": false})).unwrap();
    assert_eq!(r["complete"], json!(false), "clearing a step that is not marked is no error");
    assert_eq!(app.ui.learn_progress.steps.get("gradient"), Some(&vec![2]));
    assert!(app.ui.learn_progress.finished.is_empty());
}

/// The UI state after its preferences are saved and read again, as at the next start.
fn restarted(app: &VectorcraftApp) -> crate::state::UiState {
    let bytes = serde_json::to_vec(&app.ui).unwrap();
    crate::state::UiState::read_preferences(&bytes).expect("the preferences read").ui.sanitized()
}

/// The preferences keep the tutorials finished and the steps marked; the opened samples, the
/// Learn view and a tool's mark last only while the app runs, so a step can be marked again only
/// after View more.
#[test]
fn the_preferences_keep_the_progress() {
    let mut app = app();
    app.run("learn.openSample", json!({"tutorial": "pen-paths"})).unwrap();
    app.run("learn.finish", json!({"tutorial": "pen-paths"})).unwrap();
    app.run("learn.openSample", json!({"tutorial": "gradient"})).unwrap();
    for step in [2, 0] {
        app.run("learn.markStep", json!({"tutorial": "gradient", "step": step})).unwrap();
    }
    let list = app.run("learn.list", json!({})).unwrap();
    let ui = restarted(&app);
    assert_eq!(ui.learn_progress, app.ui.learn_progress);
    assert_eq!(ui.learn_progress.steps.get("gradient"), Some(&vec![0, 2]));
    assert_eq!((ui.learn_practice.clone(), ui.learn.clone(), ui.learn_locate.is_none()), (Practice::default(), View::default(), true));

    let mut next = self::app();
    next.ui = ui;
    assert_eq!(next.run("learn.list", json!({})).unwrap(), list);
    assert_eq!(next.run("learn.next", json!({"tutorial": "pen-paths"})).unwrap()["tutorial"], "smooth-curves");
    let again = next.run("learn.finish", json!({"tutorial": "pen-paths"})).unwrap();
    assert_eq!(again, json!({"tutorial": "pen-paths", "finished": true, "next": "smooth-curves"}), "finishing again needs no sample");
    assert_eq!(next.ui.learn_progress.finished, ["pen-paths"]);
    let open = "open the practice sample of `gradient` first (see learn.openSample)";
    assert_eq!(next.run("learn.markStep", json!({"tutorial": "gradient", "step": 1})).unwrap_err(), open);
}

/// Saved preferences with `learn_progress` set to `progress` (left out for None), and
/// `control_bar` on, read as at a start.
fn read_progress(progress: Option<Value>) -> crate::state::UiState {
    let mut saved = serde_json::to_value(crate::state::UiState::default()).unwrap();
    let fields = saved.as_object_mut().unwrap();
    fields.insert("control_bar".into(), json!(true));
    match progress {
        Some(p) => fields.insert("learn_progress".into(), p),
        None => fields.remove("learn_progress"),
    };
    let ui = crate::state::UiState::read_preferences(&serde_json::to_vec(&saved).unwrap()).expect("the preferences read").ui;
    assert!(ui.control_bar, "the other preferences read as usual");
    ui
}

/// Preferences saved before the progress was kept read with none. Saved progress keeps only the
/// catalog's tutorials and steps, each once, and a value of the wrong kind, or a huge list, does not
/// stop the rest of the preferences from reading.
#[test]
fn saved_progress_is_read_leniently() {
    assert!(read_progress(None).learn_progress.is_empty());
    for bad in [json!("garbage"), json!(3), json!(null), json!([1, 2]), json!({"finished": "pen-paths", "steps": [0]})] {
        assert!(read_progress(Some(bad.clone())).learn_progress.is_empty(), "{bad}");
    }
    let ui = read_progress(Some(json!({
        "finished": ["pen-paths", "nope", 3, "pen-paths", "gradient"],
        "steps": {
            "gradient": [0],
            "smooth-curves": [2, 0, 2, 99, -1, "1", 1.5],
            "nope": [0],
            "copy-colors": "x",
            "add-headline": [],
        },
    })));
    assert_eq!(ui.learn_progress.finished, ["pen-paths", "gradient"]);
    let steps: Vec<(&str, Vec<usize>)> = ui.learn_progress.steps.iter().map(|(id, s)| (*id, s.clone())).collect();
    assert_eq!(steps, [("smooth-curves", vec![0, 2])], "a finished tutorial keeps no marks");
    let ui = read_progress(Some(json!({"finished": vec!["pen-paths"; 100_000], "steps": {"smooth-curves": vec![1; 100_000]}})));
    assert_eq!(ui.learn_progress.finished, ["pen-paths"]);
    assert_eq!(ui.learn_progress.steps.get("smooth-curves"), Some(&vec![1]));
}
