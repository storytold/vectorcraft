# Paths with geometry effects in saved `.ai` files

- A path or compound path painted with solid colors keeps a Transform, Twist, Free Distort, Zig Zag or Pucker & Bloat effect of its own live in the editing data of a saved `.ai` file, also when it isn't linked to a graphic style. Before, only a path linked to a style with the effect kept it, and another path was written as its drawn look.
- Saving warns when a path or compound path is written as its drawn look without a geometry effect that the editing data can't hold, such as Roughen, Tweak, a Transform with Random, or a Transform on a path with a gradient or an opacity mask. Before, the effect was left out without a warning.
- Paths with Zig Zag or Pucker & Bloat share the file's outline comparison budget. When a path needs more than remains, saving writes its drawn look and warns that the effect is left out of the editing data.

Which effects are kept, and on which paths, are VectorCraft's own rules: a saved effect is one that VectorCraft reads back as it was.

Tests: `crates/eps/src/ai_editing/tests.rs`.
