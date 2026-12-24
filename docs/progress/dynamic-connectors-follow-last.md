# Smart Connectors: a new connector follows the one selected last

- The Smart Connector tool starts with a rounded elbow and an end arrowhead, in place of a straight line without one.
  `connector.create` has the same defaults: `route` is `rounded` and `arrow` is `true` where they are not given.
  Changed for the automation interface: a call that gave neither used to draw a straight line without an arrowhead.
- A new connector follows the connector selected last: the one just drawn, or the last of those selected with
  another tool before drawing. The tool's route and arrowhead options become that connector's, and the new connector
  takes its stroke (color, weight, dashes, both arrowheads) and its corner radius. A route or arrowhead option set
  after that stays until the followed connector changes or another is selected.
- The connector is still followed once nothing is selected. When it is gone and none is selected, a new connector
  has the tool's options and the current stroke, as before.
- `connector.create` takes `like`, a connector's id, for the same from the automation interface: the appearance and
  corner radius, and the route and end arrowhead where `route` and `arrow` are not given.

Not done: the followed connector is remembered by id in the tool, not per document, so after a switch to another
document an id there that is also a connector is followed. Checked in unit tests of the tool and the command, not in
the running app.
