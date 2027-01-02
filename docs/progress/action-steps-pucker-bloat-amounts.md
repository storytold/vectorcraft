Actions with a Pucker & Bloat step move the anchors as far as they did in the version that recorded them. When VectorCraft 0.27 plays a step saved here that applies the effect with an amount up to 100%, the anchors end up in the same places. The amount moved an anchor half as far up to 0.27.

- A step that applies a Pucker & Bloat is saved with its amount doubled, in action set files and the preferences, and halved when it is read.
- An amount past 100% either way is saved as it is, with `puckerBloatAmount: "full"` beside it.
- An `effect.setParams` step with an `amount` names no effect. One from before gets `puckerBloatAmount: "half"`, which halves the amount when the effect it changes is a Pucker & Bloat. One saved here has `puckerBloatAmount: "full"`.
- An action set file is version 15, which earlier versions refuse, when it applies an amount past 100% or has an `effect.setParams` step recorded here that gives an `amount` or an `angle`, of any effect. So is one with an unknown `puckerBloatAmount` in a step that applies a Pucker & Bloat, or an unknown `puckerBloatAmount` or `scribbleAngle` in an `effect.setParams` step, also when the step gives no `amount` or `angle`. Playback refuses such a step. Earlier versions ignore the words that say how the value counts, and would move the anchors half as far or slope a Scribble's lines the other way. They still do so with such a step in the preferences.
- An action recorded in a nightly build from after 0.27, before this change, has nothing that tells it from one recorded in 0.27. If that build already moved the anchors the whole amount, they move half as far now. Record the step again, or double its amount when that was up to 100%.

Tests

- `crates/ui-egui/src/panels/actions/effect_values.rs`: `an_action_set_from_before_moves_the_anchors_as_far`, `an_action_set_from_before_replays_with_halved_amounts`, `a_saved_action_set_reads_back_with_its_amounts`, `an_edit_that_counts_as_it_does_now_needs_version_15`, `the_word_beside_an_applied_amount_says_how_it_is_read`, `preferences_keep_the_amounts_and_read_those_from_before`
- `crates/engine-tests-paint/src/cmd/effectcmd/tests.rs`: `an_amount_given_as_half_is_halved_for_a_pucker_and_bloat_only`
- `crates/engine-tests-paint/src/tests/effectedit.rs`: `a_batch_checks_the_pucker_and_bloat_word_before_saving`
- `crates/engine-tests-files/src/tests/nativefile.rs`: `saved_effect_values_of_each_document_version_move_a_corner_alike`, for the values in documents

Headline numbers unchanged.
