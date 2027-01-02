# Adding and applying a library style or swatch is one undo step

- `graphicStyle.addFromLibrary` and `swatch.library.add` with `apply`, and `addon.color.applyNearestSwatch` with a library, add and apply in one undo step at every History States setting and memory limit. When applying fails, nothing is added.
- Typing in progress ends as an undo step of its own before these commands, before `library.use` with a spot color, a pattern, a text style or a linked graphic, and before `library.addToCharacterStyles`. In an open undo group it is a part of the group's step. With Real-time Drawing and Editing off, the journal entry of these commands keeps what it recorded of the library item.
- `svgFilter.apply` with a default filter takes one place in a history that is over its memory limit.
- Tests: `adding_and_applying_is_one_undo_step_when_the_history_lets_steps_go`, `a_library_swatch_that_cannot_be_applied_is_not_added`, `using_a_library_item_leaves_the_typing_its_own_step` and `a_default_applied_over_the_memory_budget_keeps_the_fewest_steps`.
