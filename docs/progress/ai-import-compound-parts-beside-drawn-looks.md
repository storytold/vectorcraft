`.ai` and EPS import: a compound path in which one part comes in as its drawn look no longer puts the live effects of another part on it. A compound path has one appearance, which the import takes from its last painted part. With a Transform, a Warp or aligned dashes on that part, the drawn part was reshaped a second time.

Such a compound path now comes in as the drawn looks of all its parts. Paths that paint alike join into one compound path only where they also have the same transparency and fill rule. Where each part has the same paints in turn, such as a fill and a stroke, and the parts have no transparency of their own, there is one compound path for each paint. Copies that one part draws over each other stay apart, as do parts with effects, opacity masks or knockout settings of their own. Parts that paint in other ways stay apart, in a group. The same applies to a compound path in an opacity mask, until its own style takes the place of its look.

A compound path that is a clipping path is read as before.

[Compound paths](https://helpx.adobe.com/illustrator/using/combining-objects.html) describes how the paths of a compound path share one appearance. Which looks are joined is VectorCraft's own rule.

Tests in `crates/eps-read/src/import/ai`

- `tests.rs`: `a_compound_path_with_a_part_that_keeps_its_look_is_drawn_as_the_looks`
- `tests.rs`: `a_compound_path_in_an_opacity_mask_with_a_part_that_keeps_its_look_is_drawn_as_the_looks` covers masks on layers and in symbols
- `tests.rs`: `a_compound_clipping_path_with_a_part_that_keeps_its_look_still_clips`
- `read/compound_looks.rs`: `drawn_parts_are_one_compound_path_for_each_paint`
- `read/compound_looks.rs`: `a_drawn_part_past_the_pair_comparison_limit_stays_apart`
- `read/compound_looks.rs`: `a_compound_path_with_a_look_of_its_own_comes_back_for_its_drawn_parts` checks that the compound path gets its opacity back
