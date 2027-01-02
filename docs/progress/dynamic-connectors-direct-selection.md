# Smart Connectors: one object to Direct Selection

The Direct Selection tool takes a smart connector whole, as the Selection tool does. A press on its line or on an
end selects the connector and a drag from there moves it; a marquee that touches it selects it whole; a double-click
gives it its label. The tool no longer picks an anchor, a segment or a direction handle of the connector's generated
path, marks one on hover, or adds an anchor to it. Once selected, the connector shows the same handles with both
tools.

Changed: a press on a selected connector's end with Direct Selection used to pick the end anchor so a drag would
release its binding. The end handle the connector shows does that now.

## A label is reached through its connector

A connector's label belongs to its connector as a member belongs to its group. With the Selection, Direct Selection
and Group Selection tools a press on the label selects the connector, and a drag from it moves the connector; a
marquee that reaches the label selects the connector. A double-click on the connector's line or on the label selects
the label, and while it is selected it is moved, scaled and edited like any object (one more double-click edits its
text). Selecting anything else, or a click on empty canvas, leaves the label.

Not done: this is not isolation mode. The other art is not dimmed and a single click elsewhere leaves the label,
where a group asks for a double-click. The Layers panel, Select All and `select.set` still select a label directly.
