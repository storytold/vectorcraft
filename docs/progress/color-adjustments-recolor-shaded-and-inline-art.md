# Color adjustments of shaded faces and inline art

In exports and Expand Appearance, an object's color adjustment recolors the shaded faces made by its own 3D effect or Vector Bevel. If Rendered falls back to shaded faces, as it can with a gradient fill or a later Offset Path, the adjustment usually applies after shading.

The object is recolored first in these cases.

- A visible fill or stroke has a color adjustment of its own.
- A 3D effect makes a Rendered image, or two or more fills or strokes have Rendered 3D effects that can make images. The object is recolored first even if one of those fills or strokes falls back to shaded faces. When the object has a visible 3D effect of its own, only its own effect list counts.
- A 3D effect or Vector Bevel makes no faces, as can happen on an image.

A Vector Bevel makes no faces on an image or a symbol instance. When exports or Expand Appearance turn such an object into a group of its art, for a color adjustment or a geometry effect, that group has no Vector Bevel, so its art stays flat as on the canvas.

Vector Halftone still builds its dots from the recolored art.

When a geometry effect such as Offset Path or Transform makes paths from type with inline graphics or from a placed document, the object's adjustment recolors that art too. The same applies to an envelope, blend, or Repeat that holds a symbol instance, a placed document, or type with inline graphics and has a geometry effect of its own.

A group moved by Transform effects also applies its adjustment after the move if it holds any of the following at any depth.

- It holds type with inline graphics or a placed document with a geometry effect of its own.
- It holds a placed document or inline graphic in an envelope, in a live object with a reshaping effect, in a Repeater with Distorted on and a reshaping effect on its boundary, or in an object with a 3D effect.
- It holds an object with a 3D effect that draws shaded faces, including a Rendered effect that falls back to faces. A member's Vector Bevel still uses the recolored member.

When shaded faces are the only reason to defer the adjustment, a Rendered 3D image anywhere in the group makes the group recolor its members before the move so the image takes the adjustment too. When the group has another reason to defer it, the Rendered image keeps its own colors, as on the canvas.
