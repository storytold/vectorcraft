# Smart Connectors: a new connector follows the one selected last

- The defaults are unchanged: the Smart Connector tool starts with a straight line without an arrowhead, and
  `connector.create` draws one where `route` and `arrow` are not given.
- A new connector follows the connector selected last: the one just drawn, or the last of those selected with
  another tool before drawing. The tool's route and arrowhead options become that connector's, and the new connector
  takes its stroke (color, weight, dashes, both arrowheads) and its corner radius. A route or arrowhead option set
  after that stays until the followed connector changes or another is selected.
- The connector is still followed once nothing is selected, while the tool stays chosen. When it is gone and none is selected, a new connector
  has the tool's options and the current stroke, as before.
- `connector.create` takes `like`, a connector's id, for the same from the automation interface: the appearance and
  corner radius, and the route and end arrowhead where `route` and `arrow` are not given.

Not done: the followed connector is remembered in the tool, which is made again when another tool or another
document is chosen, so it is forgotten then and a deselected connector is not followed after coming back to the
tool. Checked in unit tests of the tool and the command, not in
the running app.
