# Smart Connectors

A smart connector is a line that joins two objects and stays joined: when either object moves, scales or turns,
the connector redraws itself between them. Use connectors for flowcharts, wiring and network diagrams, org charts
and callouts. The command reference for agents and scripts is in [mcp.md](mcp.md#smart-connectors).

<p align="center">
  <img src="images/art-connector-diagram.png" alt="A small flowchart of boxes joined by rounded elbow connectors with arrowheads: Start to Check, Check to Done by a connector labelled yes that runs around a Cache box, Check down to Retry by a connector labelled no, Retry back to Start, and a dashed connector without an arrowhead from Done to Notes" width="100%">
</p>

## Drawing a connector

Choose **Smart Connector** in the Dimension flyout of the toolbar and drag from one shape or symbol instance to
another. Releasing draws the connector and selects it.

Where an end attaches depends on where the pointer is:

| Pointer | The end attaches to | It then |
|---|---|---|
| On a path's outline | That place on the outline, marked with a plus sign. Smaller plus signs mark the quarters of the segment, which the pointer sticks to, unless a clipping mask hides them | Keeps its place along the path as the object moves, scales, turns or is reshaped |
| Near a port | The center port, and on symbols and compound paths the top, right, bottom and left ports | Stays on that port |
| Inside a shape, away from its outline and ports | The whole shape (with **Attach to Whole Shapes** on, the default) | Uses the side that faces the other end, and changes side as the objects move. On a path such as a triangle or a star, the end is where the line from the middle of that side of its box toward its center meets the outline |
| On empty canvas | Nothing: the end is a free point | Stays where it is |

## Routes

A connector takes one of four routes. The tool starts with a straight line without an arrowhead; the other
routes and the arrowhead are in its options.

<p align="center">
  <img src="images/art-connector-routes.png" alt="Four pairs of boxes, each joined by a connector with an arrowhead: a straight line, a curve, an elbow with square corners and a rounded elbow" width="100%">
</p>

| Route | What it draws |
|---|---|
| **Straight** | One line between the ends |
| **Curved** | A curve that leaves each end squarely |
| **Elbow** | Level and upright legs with square corners |
| **Rounded Elbow** | An elbow with rounded corners: 8 pt, or half of a shorter leg, unless you set a corner radius |

With **Route Around Shapes** on (it starts off), a new elbow or rounded elbow that would cross a shape is drawn
around the two shapes it joins and the visible shapes in its way, and the preview shows that way while you drag.
Of a shape inside a clipping mask, only the part within the bounds of the mask is in the way.
A rounded elbow that follows a connector with a large corner radius takes a smaller one where a corner that wide
would cut through a shape it goes around.
The 32 shapes nearest its ends are looked at, so a route through a crowded drawing can still cross one further off,
and where no way around is found the plain route is drawn, which can cross a shape.
The way around is found once, when the connector is drawn. After that its corners are the connector's own: they
stay when the shapes move, so a connector whose shapes move may cross other art until you adjust it. Straight and
curved routes are never taken around.

## Tool options

The Control bar, and the Properties panel's **Smart Connector Tool** section while the tool is active, set the
route, the arrowhead, Large Arrowhead, Attach to Whole Shapes and Route Around Shapes.

A new connector follows the connector selected last, which is the one you just drew or the last of those you
selected with another tool before drawing:

- The tool's route and arrowhead options become that connector's.
- The new connector takes its stroke (color, weight, dashes and both arrowheads) and its corner radius.
- A route or arrowhead option you set after that stays, until you select another connector or change the followed
  one.
- The connector is still followed once nothing is selected, for as long as the tool stays chosen. Choosing another
  tool or another document forgets it: back in the tool, a connector is followed again once one is selected or
  drawn. When the followed connector has been deleted and no connector is selected, a new connector has the tool's
  options and the current stroke.
- A stroke you set with nothing selected is the next connector's: the followed connector then gives its route and
  arrowhead option, not its look, until a connector is selected or drawn again.

## Editing a connector

A selected connector shows its own handles in place of a bounding box and anchor points, with the Selection,
Direct Selection and Smart Connector tools. Each drag is one undo step and Esc cancels it.

<p align="center">
  <img src="images/shot-connector-handles.png" alt="VectorCraft with a rounded elbow connector selected between two boxes: a square handle at each end, a dot at the middle of each leg, the corner radius widget inside the first corner, the connector's Contextual Task Bar below it and the Smart Connector section of the Properties panel" width="100%">
</p>

| Handle | Where | Dragging it |
|---|---|---|
| Square | Each end | Attaches the end somewhere else, as when drawing: with the Smart Connector tool and Attach to Whole Shapes off, an end dropped inside a shape stays a free point. Alt keeps it a free point; Shift keeps a free end to 45° steps. With the Smart Connector tool, an end that is attached is moved with Cmd (Ctrl) held: a plain press there starts another connector from the same port, or from the whole shape when the end is attached to one |
| Dot on a leg | The middle of each leg of an elbow or rounded elbow | Moves that leg across its length. Legs drawn back into line become one |
| Ring | Each waypoint of a straight or curved route | Moves the waypoint, with Shift in 45° steps |
| Dot on a piece | The middle of each piece of a straight or curved route | Adds a waypoint the route then passes through |
| Ring around a dot | Inside the first corner of a rounded elbow | Changes the radius of all the connector's corners by as far as you drag, down to 0 |

More ways to edit:

- **Next route:** double-click a dot of a connector that is selected. A double-click that selects the connector
  with its first click, or one on its label, is a double-click on the connector ([Labels](#labels)).
- **Add or remove a waypoint** of a straight or curved route: press with Cmd (Ctrl) on the line or on a waypoint,
  without moving. An elbow has no waypoints to add this way: drag its legs.
- **Move the whole connector:** press elsewhere on the line and drag, when its ends are free.
- **Re-attaching an elbow's end** keeps its corners except the one to three nearest that end, which are found again
  around the shapes in the way.
- **A turned elbow:** an elbow with free ends that you rotate by an angle that is not a quarter turn has slanted
  legs, and shows no leg dots and no corner radius widget. Set its radius in the Properties panel or the Contextual
  Task Bar.
- The handles show while only connectors are selected. With another object selected too, the bounding box shows.

With a connector selected, the Contextual Task Bar changes its route, corner radius, arrowheads, weight, dashes and
color. The Properties panel's **Smart Connector** section changes its route, corner radius and the port of each end,
and switches its arrowheads and dashes. Weight, color and every other stroke setting are in the Stroke panel.
The first arrowhead a connector gets there has its tip on the connector's end, so that it touches the shape. A
stroke has one arrowhead alignment for both ends: a connector that has an arrowhead keeps its alignment when it gets
the other one.

### By keyboard

Each handle is a focus stop with its own name in the accessibility tree. Tab and Shift+Tab go from one to the
next, and the focused handle is ringed. The handle of an end also says whether the end is attached to a shape.

| Key | On the focused handle |
|---|---|
| Arrow keys | Move it by the keyboard increment: ten times as far with Shift, a tenth with Cmd (Ctrl). On the corner radius widget, Right and Up make the radius larger, Left and Down smaller |
| Enter or Space | On a dot that offers a waypoint, makes the waypoint there |
| Delete or Backspace | On a waypoint, removes it. On any other handle, deletes the selection |

An end moved by the arrow keys attaches when the move brings it within reach of a port, an outline or a shape, and
lets go when it moves away. The status bar says whether the end is attached or free.

## Labels

Double-click a connector with the Selection tool to give it a label where you clicked and edit its text. A
connector has one label; double-clicking a connector that has one selects it.

- The label is centred point type with a white backing that hides the line under it. Edit and style it like any
  type.
- It keeps its place along the route, and its distance from the line, as the route changes. Dragged, it takes the
  place on the route nearest to where you put it. A change of its type size or its lines leaves it centered there.
- It is deleted with its connector, and Duplicate, Copy and Paste take it along with its connector. So do Group, New
  Symbol, Redefine Symbol and Duplicate Linked, and Hide and Lock hide and lock it with its connector. It counts
  as selected with its connector for Lock and Hide of the art that is not selected or of the art above. Make
  Clipping Mask and Make Opacity Mask clip and mask it with its connector, and a Repeat, a Repeater or an Envelope made of the connector
  has it too. So do the copies Step and Repeat makes, and the copy of a connector's row that Duplicate makes in the
  Layers panel. A Cut or a Delete with the Direct Selection tool removes it with its connector, and the copies
  Replace with Top Object makes of a connector have it. A connector that Replace with Top Object replaces with a
  labeled one takes its own label with it, and Replace with Shape copies the label of a connector in the shape.
- In the art of a symbol, a pattern, a brush or an opacity mask, the label stays at its place on the route when
  the route changes because a symbol in that art changed its size, and the waypoints go along when both ends move
  alike, as on the layers.
- The steps of a blend made with a label are ordinary type. The connector in an expanded step of a blend between
  two groups keeps waypoints: between those of the two connectors when they have as many, otherwise those of the
  nearer one.
- It stays directly above its connector when the connector is arranged (Bring to Front, Bring Forward, Send
  Backward, Send to Back, Send to Current Layer), and Collect in New Layer moves it with its connector.
- A command that puts other art in the place of the connector, such as Outline Stroke or Expand, leaves the label
  as ordinary type. Rasterize has it in the image.
- An export of the selection, an asset collected for export, and a pattern, a brush and the other art made of the
  connector have its label too. With a file or an asset for each object, the label is in the one of its connector
  and has none of its own; selected without its connector, it has its own.
- Each copy of a connector in an expanded Repeat keeps its label.

## What a connector keeps

- A bound end follows its object when the object moves, scales or rotates.
- Deleting an object leaves the connector's end where it was, as a free point.
- A duplicated or pasted connector is still a connector. It is attached to the copies of the objects it joined
  that were copied with it, and free at an end whose object was not. An elbow copied without one of its objects
  keeps the line it was drawn with until an end or a leg of it is moved, and its handles are on that line. A change
  of its corner radius or between elbow and rounded elbow keeps that line too.
- Waypoints stay where they are when one attached object moves, and go along when both move alike.
- With **Large Arrowhead** on in the tool's options (off by default), a new connector's arrowheads are drawn at 200%
  with their tips on its ends, so they touch the shapes. Without it they are as the Stroke panel draws them.

## Limits

- No route avoids objects after it is drawn. Route Around Shapes applies when the connector is drawn and when an
  elbow's end is re-attached.
- The Pen and other path tools can still edit a connector's generated path, and the next reroute discards that
  edit. Use the connector's own handles.
- A connector has one corner radius for all its corners, and one label.

## Automation

Everything above is available without the window, through `connector.create`, `connector.set`, `connector.get`
and `connector.label`. Called with only its two ends, `connector.create` draws what the tool draws by default, a
straight line without an arrowhead (`route` and `arrow` choose another):

```sh
vectorcraft-cli run --cmd file.new --params '{"width":400,"height":200}' \
  --cmd shape.rectangle --params '{"x":40,"y":60,"width":80,"height":60}' \
  --cmd shape.rectangle --params '{"x":280,"y":100,"width":80,"height":60}' \
  --cmd connector.create --params '{"start":{"object":"$1.id","port":"auto"},"end":{"object":"$2.id","port":"auto"}}' \
  --export joined.png
```

The parameters of each command are in [mcp.md](mcp.md#smart-connectors).
