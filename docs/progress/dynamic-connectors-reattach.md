# Smart Connectors: re-attaching an end finds the corners beside it again

Dragging an end of an elbow or rounded elbow connector to a new place keeps the route's corners except the one to
three nearest that end, which are found again as for a new connector, around the shapes in the way. A leg that
would overshoot the new end and run back is cut. `connector.set` takes `reroute` for the same.
