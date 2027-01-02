VectorCraft 0.25.3 to 0.27 open a version 5 file with its Scribble lines sloping as they did when it was saved, and with the anchors under Pucker & Bloat in the same places (they bend straight sides less near their ends). They refuse a version 6 file with their notice about a newer version.

- Version 5 files hold Scribble angles clockwise and Pucker & Bloat amounts doubled, in a version 3 document, as those releases read them. Opening the file converts the values back. Versions 1 to 4 did this before.
- A document is saved as version 6 when version 5 can't hold it: an infinite canvas, a Pucker & Bloat amount past 100% either way, or the Mojikumi set GyomatsuYakumonoZenkakuOrHankaku, TsumeGumi or BetaGumi, whose names earlier releases refuse. Any other document is saved as version 5.
- A save with a version from 1 to 5 chosen writes the closest Mojikumi set of that version (LineEndHalf, or YakumonoHankaku for TsumeGumi) and warns, as it does for the amounts.
- A custom Mojikumi set is kept in every file version, and earlier apps use the closest preset.
- A document last saved as version 5 or 6 is saved as the version it needs now. One saved as version 4 or lower keeps that version on a standard canvas.
- A version 5 file that holds a version 5 document opens with its values as they are.
- A `.vcstyles` library is saved as version 2 with the same conversions, and as version 4 when an amount is past 100% either way.

Tests

- `crates/format/src/lib.rs`: `pucker_bloat_amounts_follow_the_document_version`, `scribble_angles_follow_the_document_version`, `a_save_without_a_version_writes_6_for_values_that_5_cannot_hold`, `a_version_5_file_with_a_version_5_document_keeps_its_values`
- `crates/doc/src/mojikumi_names.rs`: `late_mojikumi_sets_are_found_and_replaced_wherever_a_file_names_them`
- `crates/doc/src/pucker_bloat.rs`, `scribble.rs`, `twist/tests.rs`: the style library tests
- `crates/engine-tests-files/src/tests/nativefile.rs`: `a_version_5_file_of_an_earlier_release_keeps_its_look_and_its_stored_values`, `a_save_for_an_older_version_warns_of_pucker_bloat_amounts_it_cannot_hold`, `a_save_for_an_older_version_warns_of_a_mojikumi_set_it_cannot_hold`
- `crates/engine-tests-files/src/tests/canvas.rs`: `a_save_after_a_large_pucker_bloat_amount_writes_the_version_that_holds_it`

Headline numbers unchanged.
