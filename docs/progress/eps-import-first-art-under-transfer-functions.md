# EPS import: art that its clips hide isn't the first art under transfer functions

An image goes through the transfer functions in force when it is the first art that they paint. Art counts as painted when its outline, its gradient or mesh, and all of its clips have an area in common. Type counts by its bounds.

A path of more than 20 elements isn't compared with the others. Such art counts as painted when that path covers some of the area that all the bounds share. The same holds when the common area can't be worked out, or when comparing the areas takes more than the budget that one file has for it. The import goes on in each case.
