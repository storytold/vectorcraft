# Black-and-white pictures in FreeHand drawings open where the drawing puts them

The box that a FreeHand drawing stores for a black-and-white (1-bit) picture is often the box of its black dots, without
the white border around them. Such a picture stored in the drawing now opens with its dots in that box and its white
border around it. Before, the whole picture was squeezed into the box, so its dots were smaller than in the drawing and
out of place. An imported picture keeps all its pixels. The size of the box at the resolution of the picture's file says
which part it holds, so a picture placed whole stays where it was, as do color and gray pictures and files without a
resolution. A picture that the drawing only links to still fills its box whole. A picture whose dots cannot be found
fills its box whole and gives a warning. A picture whose white border passes the edge of the drawing area is left out.
Tests: `crates/import/src/freehand.rs`, `crates/import/src/freehand/dots.rs`, `crates/freehand/src/tests.rs`. Headline
numbers unchanged.
