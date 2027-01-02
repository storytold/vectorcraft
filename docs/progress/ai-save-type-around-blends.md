# Area type around blends in saved `.ai` files

- Area type that [wraps around](https://helpx.adobe.com/illustrator/desktop/design-with-text/add-manage-text/wrap-or-unwrap-text-around-objects.html) a blend stays type in the editing data of a saved `.ai` file, also when the blend is written as its steps. Before, it was saved as outlines.
- This holds for a blend on the layers that has no spine of its own, effects or opacity mask, and whose key objects are shown paths, compound paths and groups with at most one solid fill and one plain solid stroke each. Around another blend, and in symbols and opacity masks, the type is still saved as outlines, with a warning.
- Area type around a compound shape, or in one, is saved as outlines with a warning. Before, it stayed type and could flow around another area after reopening.

Text wraps around the bounds of a blend, and which blends are covered, are VectorCraft's own rules.

Tests: `crates/eps/src/ai_editing/tests.rs`.
