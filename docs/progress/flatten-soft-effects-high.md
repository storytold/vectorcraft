# Flatten Transparency keeps soft effects soft at High Resolution

Object › Flatten Transparency with Anti-alias off, as in the High Resolution preset, keeps the fade of a Drop Shadow, Outer Glow, blur or Feather, on an object, on its fill or stroke and on a group. So does an image that fades: one with partly transparent pixels, such as a shadow that Expand Appearance made, and one with an image as its opacity mask. Before, each pixel of them became fully opaque or fully clear. Paths and type alone still get hard edges. EPS export and PDF files without transparency already kept these fades.

The setting is for the whole flattened image: a hard edge of a path in the same image as a soft effect is smooth too, as with the Medium and Low presets.

Tests: `crates/flatten/src/apply.rs` and `crates/engine-tests-files/src/tests/flatten.rs`.
