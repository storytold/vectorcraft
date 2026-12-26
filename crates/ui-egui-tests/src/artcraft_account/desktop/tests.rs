//! Preferences › ArtCraft Account, over a stand-in for the account service and one for the shared sign-in. Nothing here
//! asks the live service, the browser or this computer's password storage.

use craft::artcraft_account::Account as Person;
use craft::suite_account::Memory;
use serde_json::{Value, json};
use vectorcraft_engine::Session as Engine;

use super::super::Settings;
use super::*;
use crate::Services;
use crate::state::UiState;

include!("../../../../ui-egui/src/tests/support/artcraft_account/desktop/tests.rs");

/// The preferences with `artcraft` set to `value` (left out for `None`), read as at a start.
fn read_settings(value: Option<Value>) -> Settings {
    let mut saved = serde_json::to_value(UiState::default()).unwrap();
    let fields = saved.as_object_mut().unwrap();
    match value {
        Some(value) => fields.insert("artcraft".into(), value),
        None => fields.remove("artcraft"),
    };
    UiState::read_preferences(&serde_json::to_vec(&saved).unwrap()).expect("the preferences read").ui.artcraft
}

#[test]
fn artcraft_is_on_unless_the_person_turned_it_off() {
    assert!(VectorcraftApp::new(Engine::new(), Services::default()).ui.artcraft.on);
    assert!(read_settings(None).on, "preferences from before the page");
    assert!(read_settings(Some(json!({}))).on);
    assert!(!read_settings(Some(json!({"on": false}))).on, "off stays off");
}

#[test]
fn the_shared_list_names_the_account_without_the_password_storage() {
    let folder = tempfile::tempdir().unwrap();
    let store = |tokens: Memory| Store::at(Some(folder.path().to_path_buf()), tokens);
    let tokens = Memory::new();
    let shared = SharedStore::new(store(tokens.clone()), store(tokens));
    assert_eq!(shared.listed().unwrap(), None);
    shared.set(&SavedSignIn::new(Person::new("user_1", "mira"), Secret::new(SESSION))).unwrap();
    // Another app on this computer, whose password storage is locked.
    let locked = SharedStore::new(store(Memory::refusing("locked")), store(Memory::refusing("locked")));
    let first = locked.listed().unwrap().unwrap();
    assert_eq!((first.id.as_str(), first.name.as_str()), ("user_1", "mira"));
    assert!(locked.get().is_err());
    assert_eq!(locked.listed().unwrap(), Some(first.clone()), "reading it again is no new sign-in");
    // The same person signs in again.
    shared.set(&SavedSignIn::new(Person::new("user_1", "mira"), Secret::new("needle-session.newer"))).unwrap();
    let second = locked.listed().unwrap().unwrap();
    assert_eq!(second.id, "user_1");
    assert_ne!(second.sign_in, first.sign_in);
    shared.delete().unwrap();
    assert_eq!(locked.listed().unwrap(), None);
    shared.set(&SavedSignIn::new(Person::new("user_1", "mira"), Secret::new(SESSION))).unwrap();
    let third = locked.listed().unwrap().unwrap();
    assert!(third.sign_in != first.sign_in && third.sign_in != second.sign_in);
}
