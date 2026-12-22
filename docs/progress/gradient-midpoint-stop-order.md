# Gradient midpoints stored outside 1% to 99% keep the stops in order

A document or an SVG file can hold a gradient midpoint outside the 13% to 87% that the Gradient panel allows. Drawing a gradient by sampling holds such a midpoint to 1% to 99% of the way to the next stop. Every place that turns the midpoint into a stop or a position now holds it the same way: the stops of Classic, Perceptual and hue gradients, the ink curves of spot and CMYK gradients, PDF and EPS shadings in spot inks, the columns and rings of an expanded mesh, blend steps between gradients with different numbers of stops, and the midpoint diamond of the Gradient tool. Before, they used the stored number, so a midpoint of 0% or 100% put the halfway stop on one of the two stops around it, and one further out put it past them. The stored midpoint does not change.

Tests cover the order of the stops for each method, the ink curves, the CMYK ramp, blend steps, PDF and EPS shadings, and Expand to a gradient mesh.
