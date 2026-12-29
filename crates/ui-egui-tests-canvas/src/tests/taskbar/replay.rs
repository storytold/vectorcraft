//! The Contextual Task Bar's members run only when something they show changed: idle frames and a pan replay them, and
//! each kind of value they show brings them back.

use super::*;

/// Undo puts back the size the bar shows.
#[test]
fn undo_brings_the_members_back() {
    let mut app = app();
    type_with_a_size_list(&mut app);
    on_canvas(&mut app, |rig| {
        rig.settle();
        rig.app().run("text.setStyle", json!({"size": 31})).unwrap();
        assert!(rig.has_text("31 pt"), "the new size");
        rig.app().run("edit.undo", json!({})).unwrap();
        assert!(rig.has_text("20 pt"), "the size undo put back");
    });
}

/// A size being typed into the field stays over a pan and resizes the type it was typed for. When other type of the
/// same size is selected before Enter, that type keeps its size.
#[test]
fn a_size_being_typed_stays_with_its_type() {
    for other_selected in [false, true] {
        let mut app = app();
        let other = type_with_a_size_list(&mut app);
        let typed = type_with_a_size_list(&mut app);
        on_canvas(&mut app, |rig| {
            let field = rig.painted("20 pt").into_iter().next().expect("the size field").center();
            rig.fx.click_at(field);
            rig.fx.key(Key::A, Modifiers::COMMAND);
            rig.fx.type_text("33");
            rig.app().view_mut().unwrap().center.x += 12.0;
            rig.fx.frame(vec![]);
            assert!(rig.fx.texts().iter().any(|t| t.text == "33"), "the typed size stays over a pan");
            if other_selected {
                select(&mut rig.app(), &[other]);
                rig.fx.frame(vec![]);
            }
            rig.fx.key(Key::Enter, Modifiers::NONE);
            rig.settle();
            assert_eq!(sizes(&rig.app(), typed), [("Hello".to_string(), 33.0)], "other selected: {other_selected}");
            assert_eq!(sizes(&rig.app(), other), [("Hello".to_string(), 20.0)], "the other type keeps its size");
        });
    }
}
