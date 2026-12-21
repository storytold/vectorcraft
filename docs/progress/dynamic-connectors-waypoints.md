Smart Connectors have waypoints: points the route passes through between its ends, set with `connector.set {waypoints}` and reported by `connector.get` with the places new ones are offered. A selected connector shows its own handles on the canvas in place of a bounding box and anchor points, with the Selection, Direct Selection and Smart Connector tools: dragging an end attaches it somewhere else, dragging the line or a plus sign adds a waypoint, dragging a waypoint moves it or drops it back onto the line to remove it, and a Cmd-press adds or removes one. Waypoints go along when both attached objects move alike.

A rounded elbow's corner radius is adjustable (`connector.set {radius}`, Corner Radius in the Properties panel), and a connector's arrowheads are drawn with their tips on its ends.

The waypoint pressed last is ringed: Delete removes it and the arrow keys move it by the keyboard increment (`connector.set {nudge}`), while its connector is what is selected. A double click on a connector's line gives it the next route.

Not done: the Pen and other path tools can still edit a connector's generated path, and the next reroute discards that edit. The handles are drawn marks of the canvas's selection widgets and are not yet separate entries in the accessibility tree.
