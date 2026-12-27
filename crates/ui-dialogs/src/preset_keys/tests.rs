use super::*;

#[test]
fn a_key_follows_its_preset_and_not_its_name() {
    let mut keys = PresetKeys::default();
    keys.list(["Alpha", "Beta"].into_iter());
    let [alpha, beta] = keys.keys().collect::<Vec<_>>()[..] else { panic!("a key each") };
    assert_ne!(alpha, beta);

    keys.renamed("Alpha", "Proofs");
    keys.renamed("Beta", "Alpha");
    keys.list(["Alpha", "Proofs"].into_iter());
    assert_eq!(keys.keys().collect::<Vec<_>>(), [beta, alpha], "in the order listed");
    assert_eq!((keys.name(alpha), keys.name(beta)), (Some("Proofs"), Some("Alpha")));

    keys.removed("Alpha");
    keys.list(["Proofs", "Alpha"].into_iter());
    assert_eq!(keys.name(beta), None, "the preset is gone, though another has its name");
    assert_eq!(keys.key("Proofs"), Some(alpha));
    assert!(keys.key("Alpha").is_some_and(|key| key != alpha && key != beta));

    // Two presets of one name are told apart.
    keys.list(["Alpha", "Alpha"].into_iter());
    let [first, second] = keys.keys().collect::<Vec<_>>()[..] else { panic!("a key each") };
    assert_ne!(first, second);
    keys.renamed_at(1, "Beta");
    keys.list(["Alpha", "Beta"].into_iter());
    assert_eq!((keys.position(first), keys.position(second)), (Some(0), Some(1)), "the second one was renamed");
    keys.renamed_at(1, "Alpha");
    keys.removed_at(0);
    keys.list(["Alpha"].into_iter());
    assert_eq!((keys.position(first), keys.position(second)), (None, Some(0)), "the first one was deleted");
}
