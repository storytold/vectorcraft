# Images whose drawn look holds their shadow in `.ai` files

- An image with a Warp or Transform and a shadow, glow, feather or blur in a `.ai` file opens as the image with all of its effects live when its drawn art holds that shadow, glow or blur as an image and matches. Before, only drawn art without them matched, and the image opened as plain art.
- The image still opens as its drawn art when the two differ, and when the file has used up the comparisons that one opening makes. An image compared with its shadow takes three times as many of them as one compared without it. A shadow in a blend mode that would draw differently over other art than the drawn art does counts as a difference. It also does for a path whose brushed stroke is compared with drawn art that holds the shadow as an image.

Tests: `crates/eps-read/src/import/ai/tests.rs`.
